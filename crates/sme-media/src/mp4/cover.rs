// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2001 Fabrice Bellard
// Copyright (c) 2009 Baptiste Coudurier <baptiste dot coudurier at gmail dot com>
// Copyright (c) Stratos Contributors. Modified: parse MP4 cover art as a stream, 2026-10-26.
// Derived from: ffmpeg/libavformat/mov.c @ 1041abdc962f

//! MP4 cover art (`covr` in `udta/meta/ilst` or `meta/ilst`) as a video stream with `disposition.attached_pic`.
//!
//! Matches FFmpeg's `mov_read_covr` (`mov.c:231-271`, `476-487`) and `ff_add_attached_pic` (`demux_utils.c:107-140`).

use crate::codec::CodecId;
use crate::frame_rate::reduce;
use crate::malformed::Result;
use crate::mp4::boxes::BoxNode;
use crate::mp4::tags;
use crate::probe::{Disposition, Rational, StreamExtra, StreamInfo, StreamKind, TimeValue};
use crate::source::{ByteSource, read_loadable};

fn children<'a>(nodes: &'a [BoxNode], parent: usize) -> impl Iterator<Item = usize> + 'a {
    let depth = nodes.get(parent).map_or(usize::MAX, |n| n.depth);
    nodes
        .iter()
        .enumerate()
        .skip(parent + 1)
        .take_while(move |(_, n)| n.depth > depth)
        .filter_map(move |(i, n)| (n.parent == Some(parent)).then_some(i))
}

fn load_node(source: &mut dyn ByteSource, node: &BoxNode) -> Result<(Vec<u8>, u64)> {
    let data = read_loadable(source, node.header.payload_offset(), node.header.payload_size())?;
    Ok((data, node.header.offset))
}

/// Named limit on the cover art image size in bytes (16 MiB).
pub const MAX_COVER_ART_BYTES: usize = 16 * 1024 * 1024;

/// Parsed image properties from a cover image header (JPEG or PNG).
#[derive(Debug, Clone)]
pub struct CoverImage {
    /// Codec (`Mjpeg` or `Png`).
    pub codec: CodecId,
    /// Image width in pixels.
    pub width: u32,
    /// Image height in pixels.
    pub height: u32,
    /// Pixel format (`yuvj420p`, `rgb24`, etc.).
    pub pix_fmt: &'static str,
    /// Codec profile (`Baseline` for JPEG, `None` for PNG).
    pub profile: Option<&'static str>,
    /// Color range (`pc`).
    pub color_range: Option<&'static str>,
    /// Color space (`bt470bg` for JPEG, `gbr` for PNG).
    pub color_space: Option<&'static str>,
    /// Chroma location (`center` for JPEG, `None` for PNG).
    pub chroma_location: Option<&'static str>,
    /// Bits per raw sample (`8` for JPEG, `None` for PNG).
    pub bits_per_raw_sample: Option<u8>,
    /// Sample aspect ratio (`1:1`).
    pub sample_aspect_ratio: Option<Rational>,
    /// Display aspect ratio (`16:9`, etc.).
    pub display_aspect_ratio: Option<Rational>,
}

/// Parses image dimensions and format from a JPEG header (`SOI` .. `SOF0`/`SOF2`).
pub fn parse_jpeg(data: &[u8]) -> Option<CoverImage> {
    if data.len() < 4 || data.first() != Some(&0xff) || data.get(1) != Some(&0xd8) {
        return None;
    }
    let mut idx = 2;
    let mut sar = None;
    while idx + 1 < data.len() {
        if data.get(idx) != Some(&0xff) {
            idx += 1;
            continue;
        }
        while idx < data.len() && data.get(idx) == Some(&0xff) {
            idx += 1;
        }
        if idx >= data.len() {
            break;
        }
        let marker = *data.get(idx)?;
        idx += 1;
        // Standalone markers without length:
        if marker == 0xd8 || marker == 0x01 || (0xd0..=0xd7).contains(&marker) {
            continue;
        }
        if marker == 0xd9 || marker == 0xda {
            // EOI or SOS: compressed scan data begins
            break;
        }
        let len_bytes = data.get(idx..idx + 2)?;
        let seg_len = usize::from(u16::from_be_bytes(<[u8; 2]>::try_from(len_bytes).ok()?));
        if seg_len < 2 || idx.checked_add(seg_len)? > data.len() {
            return None;
        }
        let payload = data.get(idx + 2..idx + seg_len)?;
        idx += seg_len;

        // APP0 (JFIF)
        if marker == 0xe0 && payload.starts_with(b"JFIF\0") && payload.len() >= 14 {
            let x_bytes = payload.get(8..10);
            let y_bytes = payload.get(10..12);
            if let (Some(xb), Some(yb)) = (x_bytes, y_bytes) {
                if let (Ok(xa), Ok(ya)) = (<[u8; 2]>::try_from(xb), <[u8; 2]>::try_from(yb)) {
                    let x_dens = u16::from_be_bytes(xa);
                    let y_dens = u16::from_be_bytes(ya);
                    if x_dens > 0 && y_dens > 0 {
                        sar = Some(reduce(u64::from(x_dens), u64::from(y_dens), 1024 * 1024));
                    }
                }
            }
        }

        // SOF0 (Baseline) or SOF2 (Progressive)
        if marker == 0xc0 || marker == 0xc2 {
            let precision = *payload.first()?;
            let h_bytes = payload.get(1..3)?;
            let w_bytes = payload.get(3..5)?;
            let height = u32::from(u16::from_be_bytes(<[u8; 2]>::try_from(h_bytes).ok()?));
            let width = u32::from(u16::from_be_bytes(<[u8; 2]>::try_from(w_bytes).ok()?));
            if width == 0 || height == 0 {
                return None;
            }
            let components = *payload.get(5)?;
            let profile = if marker == 0xc0 {
                Some("Baseline")
            } else {
                Some("Progressive")
            };
            // Only what was measured against the reference decoder (2026-10-26: 8-bit baseline with three
            // components; `mjpegdec.c` takes the format from the luma-to-chroma sampling ratio, both chroma components
            // alike (a 2x2/1x2 file is 4:2:2). Grey, progressive, 12-bit and other layouts are left to ffprobe.
            if marker != 0xc0 || precision != 8 || components != 3 {
                return None;
            }
            let factors = |k: usize| payload.get(7 + 3 * k).map(|b| (b >> 4, b & 0x0f));
            let (luma, cb, cr) = (factors(0)?, factors(1)?, factors(2)?);
            if cb != cr || cb.0 == 0 || cb.1 == 0 || luma.0 % cb.0 != 0 || luma.1 % cb.1 != 0 {
                return None;
            }
            let pix_fmt = match (luma.0 / cb.0, luma.1 / cb.1) {
                (2, 2) => "yuvj420p",
                (2, 1) => "yuvj422p",
                (1, 1) => "yuvj444p",
                _ => return None,
            };
            let (color_space, chroma_location) = (Some("bt470bg"), Some("center"));

            let sar_val = sar.unwrap_or(Rational { num: 1, den: 1 });
            let dar_val = reduce(
                u64::from(width).saturating_mul(sar_val.num),
                u64::from(height).saturating_mul(sar_val.den),
                1024 * 1024,
            );

            return Some(CoverImage {
                codec: CodecId::Mjpeg,
                width,
                height,
                pix_fmt,
                profile,
                color_range: Some("pc"),
                color_space,
                chroma_location,
                bits_per_raw_sample: Some(precision),
                sample_aspect_ratio: Some(sar_val),
                display_aspect_ratio: Some(dar_val),
            });
        }
    }
    None
}

/// Parses image dimensions and format from a PNG header (`IHDR` chunk).
pub fn parse_png(data: &[u8]) -> Option<CoverImage> {
    if !data.starts_with(b"\x89PNG\r\n\x1a\n") || data.len() < 33 {
        return None;
    }
    let ihdr_len_bytes = data.get(8..12)?;
    let ihdr_len = usize::try_from(u32::from_be_bytes(<[u8; 4]>::try_from(ihdr_len_bytes).ok()?)).ok()?;
    if ihdr_len != 13 || data.get(12..16) != Some(b"IHDR") {
        return None;
    }
    let w_bytes = data.get(16..20)?;
    let h_bytes = data.get(20..24)?;
    let width = u32::from_be_bytes(<[u8; 4]>::try_from(w_bytes).ok()?);
    let height = u32::from_be_bytes(<[u8; 4]>::try_from(h_bytes).ok()?);
    if width == 0 || height == 0 {
        return None;
    }
    let bit_depth = *data.get(24)?;
    let color_type = *data.get(25)?;
    let pix_fmt = match (color_type, bit_depth) {
        (0, 8) => "gray",
        (0, 16) => "gray16be",
        (2, 8) => "rgb24",
        (2, 16) => "rgb48be",
        (3, _) => "pal8",
        (4, 8) => "ya8",
        (4, 16) => "ya16be",
        (6, 8) => "rgba",
        (6, 16) => "rgba64be",
        _ => return None,
    };

    let mut sar = None;
    let mut idx = 33; // 8 (sig) + 4 (len) + 4 (IHDR) + 13 (data) + 4 (crc)
    while idx + 8 <= data.len() {
        let len_bytes = data.get(idx..idx + 4)?;
        let chunk_len = usize::try_from(u32::from_be_bytes(<[u8; 4]>::try_from(len_bytes).ok()?)).ok()?;
        let chunk_type = data.get(idx + 4..idx + 8)?;
        if chunk_type == b"pHYs" && chunk_len >= 9 {
            let phys_data = data.get(idx + 8..idx + 8 + chunk_len)?;
            let px_bytes = phys_data.get(0..4)?;
            let py_bytes = phys_data.get(4..8)?;
            let ppu_x = u32::from_be_bytes(<[u8; 4]>::try_from(px_bytes).ok()?);
            let ppu_y = u32::from_be_bytes(<[u8; 4]>::try_from(py_bytes).ok()?);
            if ppu_x > 0 && ppu_y > 0 {
                sar = Some(reduce(u64::from(ppu_x), u64::from(ppu_y), 1024 * 1024));
            }
        }
        idx = idx.checked_add(12)?.checked_add(chunk_len)?;
    }

    let sar_val = sar.unwrap_or(Rational { num: 1, den: 1 });
    let dar_val = reduce(
        u64::from(width).saturating_mul(sar_val.num),
        u64::from(height).saturating_mul(sar_val.den),
        1024 * 1024,
    );

    Some(CoverImage {
        codec: CodecId::Png,
        width,
        height,
        pix_fmt,
        profile: None,
        color_range: Some("pc"),
        color_space: Some("gbr"),
        chroma_location: None,
        bits_per_raw_sample: None,
        sample_aspect_ratio: Some(sar_val),
        display_aspect_ratio: Some(dar_val),
    })
}

/// Converts a parsed [`CoverImage`] into a [`StreamInfo`] matching `ff_add_attached_pic`.
pub fn stream_info_from_cover(image: CoverImage, index: usize, duration: Option<TimeValue>) -> StreamInfo {
    let duration_ts = duration.and_then(|d| d.in_units(90_000));
    let codec_long_name = crate::codec_long_name::long_name(&image.codec).unwrap_or("");

    StreamInfo {
        index,
        kind: StreamKind::Video,
        codec: image.codec,
        codec_tag: 0,
        width: Some(image.width),
        height: Some(image.height),
        sample_rate: None,
        channels: None,
        channel_layout: None,
        bit_rate: None,
        duration,
        time_base: Rational { num: 1, den: 90000 },
        r_frame_rate: Some(Rational { num: 90000, den: 1 }),
        avg_frame_rate: Some(Rational { num: 0, den: 0 }),
        profile: image.profile.map(str::to_owned),
        level: Some(-99),
        pix_fmt: Some(image.pix_fmt.to_owned()),
        sample_aspect_ratio: image.sample_aspect_ratio,
        display_aspect_ratio: image.display_aspect_ratio,
        color_range: image.color_range,
        color_space: image.color_space,
        color_transfer: None,
        color_primaries: None,
        field_order: None,
        nal_length_size: None,
        bits_per_raw_sample: image.bits_per_raw_sample.map(u32::from),
        nb_frames: None,
        disposition: Disposition {
            attached_pic: true,
            ..Disposition::default()
        },
        language: None,
        tags: Vec::new(),
        tags_complete: true,
        side_data: Vec::new(),
        side_data_absent: true,
        video_signal_known: true,
        codec_private: Vec::new(),
        ffprobe_extra: Some(StreamExtra {
            codec_long_name,
            mime_codec_string: String::new(),
            coded_size: Some((image.width, image.height)),
            has_b_frames: Some(0),
            chroma_location: image.chroma_location,
            sample_fmt: None,
            bits_per_sample: 0,
            initial_padding: 0,
            id: Some(0),
            start_pts: 0,
            duration_ts,
            extradata_size: 0,
            audio_service_type: None,
        }),
    }
}

/// Reads cover art items from movie metadata (`moov/meta`, `moov/udta/meta`) and returns the parsed streams.
///
/// Returns `Ok(None)` if no cover art item exists in the file.
/// If cover art exists, returns `Ok(Some(streams))` on success, or `Ok(None)` if the cover cannot be parsed
/// (which indicates to the caller that the cover shape should fall back to ffprobe).
pub fn read_cover_streams(
    source: &mut dyn ByteSource,
    nodes: &[BoxNode],
    moov: usize,
    duration: Option<TimeValue>,
    mut next_index: usize,
) -> Result<Option<Vec<StreamInfo>>> {
    let mut metas: Vec<usize> = children(nodes, moov)
        .filter(|&i| nodes.get(i).is_some_and(|n| &n.header.fourcc == b"meta"))
        .collect();
    for udta in children(nodes, moov).filter(|&i| nodes.get(i).is_some_and(|n| &n.header.fourcc == b"udta")) {
        metas.extend(children(nodes, udta).filter(|&i| nodes.get(i).is_some_and(|n| &n.header.fourcc == b"meta")));
    }
    if metas.is_empty() {
        return Ok(None);
    }
    let mut found_cover = false;
    let mut streams = Vec::new();
    for meta in metas {
        let Some(node) = nodes.get(meta) else { continue };
        let (data, _) = load_node(source, node)?;
        let Some(start) = (4usize..data.len().saturating_sub(3))
            .step_by(4)
            .find(|&i| data.get(i..i + 4) == Some(b"hdlr"))
            .and_then(|i| i.checked_sub(4))
        else {
            continue;
        };
        for (fourcc, ilst_body) in tags::sub_boxes(data.get(start..).unwrap_or_default()) {
            if &fourcc != b"ilst" {
                continue;
            }
            for (item_tag, item_body) in tags::sub_boxes(ilst_body) {
                if &item_tag != b"covr" {
                    continue;
                }
                found_cover = true;
                for (data_tag, data_body) in tags::sub_boxes(item_body) {
                    if &data_tag != b"data" {
                        continue;
                    }
                    let Some(type_bytes) = data_body.get(0..4).and_then(|b| <[u8; 4]>::try_from(b).ok()) else {
                        continue;
                    };
                    let data_type = u32::from_be_bytes(type_bytes);
                    let Some(image_data) = data_body.get(8..) else {
                        continue;
                    };
                    if image_data.len() > MAX_COVER_ART_BYTES {
                        return Ok(None);
                    }
                    // mov_read_covr (mov.c:238-246)
                    let mut codec = match data_type {
                        0x0d => CodecId::Mjpeg,
                        0x0e => CodecId::Png,
                        _ => return Ok(None),
                    };
                    // mov_read_covr magic sniffing (mov.c:261-267)
                    if image_data.len() >= 8 {
                        if image_data.starts_with(b"\x89PNG\r\n\x1a\n") {
                            codec = CodecId::Png;
                        } else if image_data.starts_with(&[0xff, 0xd8]) {
                            codec = CodecId::Mjpeg;
                        }
                    }
                    let image_info = match codec {
                        CodecId::Mjpeg => parse_jpeg(image_data),
                        CodecId::Png => parse_png(image_data),
                        _ => return Ok(None),
                    };
                    let Some(image_info) = image_info else {
                        return Ok(None);
                    };
                    streams.push(stream_info_from_cover(image_info, next_index, duration));
                    next_index += 1;
                }
            }
        }
    }
    if !found_cover || streams.is_empty() {
        Ok(None)
    } else {
        Ok(Some(streams))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_jpeg_extracts_dimensions_and_jfif_sar() {
        let fixture = include_bytes!("../../tests/fixtures/h264_aac_covr_jpeg.mp4");
        let idx = fixture.windows(4).position(|w| w == b"covr").expect("covr box");
        let data_idx = fixture[idx..].windows(4).position(|w| w == b"data").expect("data box") + idx;
        let img = &fixture[data_idx + 12..]; // 4 len + 4 data + 4 type + 4 locale
        let info = parse_jpeg(img).expect("parsed jpeg");
        assert_eq!(info.codec, CodecId::Mjpeg);
        assert_eq!(info.width, 64);
        assert_eq!(info.height, 36);
        assert_eq!(info.pix_fmt, "yuvj420p");
        assert_eq!(info.profile, Some("Baseline"));
        assert_eq!(info.color_range, Some("pc"));
        assert_eq!(info.color_space, Some("bt470bg"));
        assert_eq!(info.chroma_location, Some("center"));
        assert_eq!(info.bits_per_raw_sample, Some(8));
        assert_eq!(info.sample_aspect_ratio, Some(Rational { num: 1, den: 1 }));
        assert_eq!(info.display_aspect_ratio, Some(Rational { num: 16, den: 9 }));
    }

    #[test]
    fn parse_png_extracts_dimensions_and_color() {
        let fixture = include_bytes!("../../tests/fixtures/h264_aac_covr_png.mp4");
        let idx = fixture.windows(4).position(|w| w == b"covr").expect("covr box");
        let data_idx = fixture[idx..].windows(4).position(|w| w == b"data").expect("data box") + idx;
        let img = &fixture[data_idx + 12..];
        let info = parse_png(img).expect("parsed png");
        assert_eq!(info.codec, CodecId::Png);
        assert_eq!(info.width, 64);
        assert_eq!(info.height, 36);
        assert_eq!(info.pix_fmt, "rgb24");
        assert_eq!(info.profile, None);
        assert_eq!(info.color_range, Some("pc"));
        assert_eq!(info.color_space, Some("gbr"));
        assert_eq!(info.chroma_location, None);
        assert_eq!(info.bits_per_raw_sample, None);
        assert_eq!(info.sample_aspect_ratio, Some(Rational { num: 1, den: 1 }));
        assert_eq!(info.display_aspect_ratio, Some(Rational { num: 16, den: 9 }));
    }

    #[test]
    fn corrupted_images_return_none() {
        assert!(parse_jpeg(&[]).is_none());
        assert!(parse_jpeg(&[0xff, 0xd8, 0x00, 0x00]).is_none());
        assert!(parse_png(&[]).is_none());
        assert!(parse_png(b"\x89PNG\r\n\x1a\n").is_none());
    }
}
