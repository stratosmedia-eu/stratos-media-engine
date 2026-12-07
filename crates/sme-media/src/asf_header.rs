// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2000, 2001 Fabrice Bellard
// Copyright (c) Stratos Contributors. Modified: bounded ASF header parser in Rust, 2026-10-30.
// Derived from: ffmpeg/libavformat/asfdec_f.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/asf_tags.c @ 1041abdc962f
//
//! Reads ASF header objects needed to describe streams and global metadata.

use std::collections::BTreeMap;

use crate::malformed::Malformed;
use crate::riff::wave_format;

const HEADER_GUID: [u8; 16] = *b"\x30\x26\xb2\x75\x8e\x66\xcf\x11\xa6\xd9\x00\xaa\x00\x62\xce\x6c";
const FILE_GUID: [u8; 16] = *b"\xa1\xdc\xab\x8c\x47\xa9\xcf\x11\x8e\xe4\x00\xc0\x0c\x20\x53\x65";
const STREAM_GUID: [u8; 16] = *b"\x91\x07\xdc\xb7\xb7\xa9\xcf\x11\x8e\xe6\x00\xc0\x0c\x20\x53\x65";
const AUDIO_GUID: [u8; 16] = *b"\x40\x9e\x69\xf8\x4d\x5b\xcf\x11\xa8\xfd\x00\x80\x5f\x5c\x44\x2b";
const VIDEO_GUID: [u8; 16] = *b"\xc0\xef\x19\xbc\x4d\x5b\xcf\x11\xa8\xfd\x00\x80\x5f\x5c\x44\x2b";
const COMMENT_GUID: [u8; 16] = *b"\x33\x26\xb2\x75\x8e\x66\xcf\x11\xa6\xd9\x00\xaa\x00\x62\xce\x6c";

const EXT_STREAM_GUID: [u8; 16] = *b"\xcb\xa5\xe6\x14\x72\xc6\x32\x43\x83\x99\xa9\x69\x52\x06\x5b\x5a";
const MAX_HEADER_BYTES: usize = 64 * 1024 * 1024;
const MAX_OBJECTS: usize = 4096;
const MAX_STREAMS: usize = 127;

/// Stream fields directly carried by an ASF stream-properties object.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AsfStream {
    /// ASF stream number (low seven bits of flags).
    pub id: u8,
    /// Media type (`audio` or `video`).
    pub kind: &'static str,
    /// Codec name inferred from the embedded WAVEFORMATEX or video compression tag.
    pub codec_name: Option<&'static str>,
    /// Codec tag in the format used by FFprobe.
    pub codec_tag: String,
    /// Audio channel count, when the stream carries WAVEFORMATEX.
    pub channels: Option<u16>,
    /// Audio sample rate, when the stream carries WAVEFORMATEX.
    pub sample_rate: Option<u32>,
    /// Audio coded sample width, when present.
    pub bits_per_sample: Option<u16>,
    /// Video width from the embedded BITMAPINFOHEADER.
    pub width: Option<u32>,
    /// Video height from the embedded BITMAPINFOHEADER.
    pub height: Option<u32>,
    /// Leak data rate from the extended stream properties object.
    pub bit_rate: Option<u32>,
}

/// Parsed fields from ASF's top-level header object.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AsfHeader {
    /// Playback duration in milliseconds after subtracting preroll.
    pub duration_ms: Option<u64>,
    /// Global title, author, copyright, and comment from the content-description object.
    pub tags: BTreeMap<String, String>,
    /// Streams in object order.
    pub streams: Vec<AsfStream>,
}

fn bad(offset: usize, reason: &'static str) -> Malformed {
    Malformed::new(u64::try_from(offset).unwrap_or(u64::MAX), reason)
}
fn bytes<const N: usize>(data: &[u8], at: usize) -> Result<[u8; N], Malformed> {
    let end = at.checked_add(N).ok_or_else(|| bad(at, "ASF offset overflow"))?;
    data.get(at..end)
        .and_then(|v| v.try_into().ok())
        .ok_or_else(|| bad(data.len(), "truncated ASF field"))
}
fn u16le(data: &[u8], at: usize) -> Result<u16, Malformed> {
    Ok(u16::from_le_bytes(bytes(data, at)?))
}
fn u32le(data: &[u8], at: usize) -> Result<u32, Malformed> {
    Ok(u32::from_le_bytes(bytes(data, at)?))
}
fn u64le(data: &[u8], at: usize) -> Result<u64, Malformed> {
    Ok(u64::from_le_bytes(bytes(data, at)?))
}
fn utf16(data: &[u8]) -> String {
    let units = data
        .chunks_exact(2)
        .filter_map(|pair| Some(u16::from_le_bytes([*pair.first()?, *pair.get(1)?])));
    String::from_utf16_lossy(&units.take_while(|unit| *unit != 0).collect::<Vec<_>>())
}

fn read_file_properties(
    payload: &[u8],
    out: &mut AsfHeader,
    offset: usize,
    actual_size: usize,
) -> Result<(), Malformed> {
    if payload.len() < 80 {
        return Err(bad(offset, "short ASF file properties object"));
    }
    let file_size = u64le(payload, 16)?;
    let play_time = u64le(payload, 40)?;
    let preroll = u32le(payload, 56)?;
    let flags = u32le(payload, 64)?;
    let actual_size = u64::try_from(actual_size).unwrap_or(u64::MAX);
    let difference = actual_size.abs_diff(file_size);
    if flags & 1 == 0 && (actual_size == 0 || file_size == 0 || difference < actual_size.min(file_size) / 20) {
        out.duration_ms = Some((play_time / 10_000).saturating_sub(u64::from(preroll)));
    }
    if u32le(payload, 68)? >= (1 << 29) {
        return Err(bad(offset + 68, "ASF minimum packet size is invalid"));
    }
    Ok(())
}

fn parse_stream(payload: &[u8], offset: usize) -> Result<AsfStream, Malformed> {
    if payload.len() < 54 {
        return Err(bad(offset, "short ASF stream properties object"));
    }
    let stream_type = bytes::<16>(payload, 0)?;
    let specific_size =
        usize::try_from(u32le(payload, 40)?).map_err(|_| bad(offset + 40, "ASF stream data size out of range"))?;
    let id = u8::try_from(u16le(payload, 48)? & 0x7f).map_err(|_| bad(offset + 48, "ASF stream id out of range"))?;
    let data_end = 54usize
        .checked_add(specific_size)
        .ok_or_else(|| bad(offset + 54, "ASF stream data size overflow"))?;
    let specific = payload
        .get(54..data_end)
        .ok_or_else(|| bad(offset + 54, "truncated ASF stream data"))?;
    if stream_type == AUDIO_GUID {
        let wave = wave_format::parse(specific).map_err(|_| bad(offset + 54, "invalid ASF WAVEFORMATEX"))?;
        let codec_name = match wave.format_tag {
            0x0160 => Some("wmav1"),
            0x0161 => Some("wmav2"),
            0x0162 => Some("wmapro"),
            0x0163 => Some("wmalossless"),
            0x0002 => Some("adpcm_ms"),
            _ => wave.codec_name,
        };
        return Ok(AsfStream {
            id,
            kind: "audio",
            codec_name,
            codec_tag: wave.codec_tag,
            channels: Some(wave.channels),
            sample_rate: Some(wave.sample_rate),
            bits_per_sample: Some(wave.bits_per_sample),
            ..AsfStream::default()
        });
    }
    if stream_type == VIDEO_GUID {
        if specific.len() < 51 {
            return Err(bad(offset + 54, "short ASF video stream data"));
        }
        let bitmap_size = usize::try_from(u32le(specific, 11)?)
            .map_err(|_| bad(offset + 65, "ASF bitmap header size out of range"))?;
        if bitmap_size < 40 || (bitmap_size > 40 && specific.len() < 11usize.saturating_add(bitmap_size)) {
            return Err(bad(offset + 65, "invalid ASF bitmap header"));
        }
        let width = u32le(specific, 15)?;
        let height = u32le(specific, 19)?;
        let bits = u16le(specific, 25)?;
        let fourcc = u32le(specific, 27)?;
        let tag = String::from_utf8_lossy(&fourcc.to_le_bytes()).into_owned();
        let codec = match tag.as_str() {
            "WMV2" => Some("wmv2"),
            "WMV3" => Some("wmv3"),
            _ => None,
        };
        return Ok(AsfStream {
            id,
            kind: "video",
            codec_name: codec,
            codec_tag: format!("0x{fourcc:08x}"),
            channels: None,
            sample_rate: None,
            bits_per_sample: Some(bits),
            width: Some(width),
            height: Some(height),
            ..AsfStream::default()
        });
    }
    Err(bad(offset, "unsupported ASF stream type"))
}

fn parse_content(payload: &[u8], tags: &mut BTreeMap<String, String>, offset: usize) -> Result<(), Malformed> {
    if payload.len() < 10 {
        return Err(bad(offset, "short ASF content description"));
    }
    let mut at = 10usize;
    for (idx, key) in ["title", "author", "copyright", "comment"].iter().enumerate() {
        let len = usize::from(u16le(payload, idx * 2)?);
        let end = at
            .checked_add(len)
            .ok_or_else(|| bad(offset + at, "ASF text length overflow"))?;
        let text = payload
            .get(at..end)
            .ok_or_else(|| bad(offset + at, "truncated ASF content text"))?;
        if len > 0 {
            tags.insert((*key).to_string(), utf16(text));
        }
        at = end;
    }
    let len = usize::from(u16le(payload, 8)?);
    let end = at
        .checked_add(len)
        .ok_or_else(|| bad(offset + at, "ASF content length overflow"))?;
    if end > payload.len() {
        return Err(bad(offset + at, "truncated ASF content data"));
    }
    Ok(())
}

fn parse_extended_stream(payload: &[u8], streams: &mut [AsfStream], offset: usize) -> Result<(), Malformed> {
    if payload.len() < 64 {
        return Err(bad(offset, "short ASF extended stream properties"));
    }
    let leak_rate = u32le(payload, 16)?;
    let stream_id = u16le(payload, 48)?;
    if let Some(stream) = streams.iter_mut().find(|s| u16::from(s.id) == stream_id) {
        stream.bit_rate = Some(leak_rate);
    }
    Ok(())
}

/// Parses an ASF file prefix through its top-level header object.
pub fn parse(data: &[u8]) -> Result<AsfHeader, Malformed> {
    if data.get(..16) != Some(HEADER_GUID.as_slice()) {
        return Err(bad(0, "invalid ASF header GUID"));
    }
    let declared_size = usize::try_from(u64le(data, 16)?).map_err(|_| bad(16, "ASF header size out of range"))?;
    let object_count = usize::try_from(u32le(data, 24)?).map_err(|_| bad(24, "ASF object count out of range"))?;
    if !(30..=MAX_HEADER_BYTES).contains(&declared_size) {
        return Err(bad(16, "ASF header size is invalid"));
    }
    if object_count > MAX_OBJECTS {
        return Err(bad(24, "ASF object count exceeds limit"));
    }
    if bytes::<2>(data, 28)? != [1, 2] {
        return Err(bad(28, "invalid ASF header reserved bytes"));
    }
    let header_end = declared_size;
    if header_end > data.len() {
        return Err(bad(data.len(), "truncated ASF header object"));
    }
    let mut out = AsfHeader::default();
    let mut at = 30usize;
    for _ in 0..object_count {
        let object_guid = bytes::<16>(data, at)?;
        let object_size =
            usize::try_from(u64le(data, at + 16)?).map_err(|_| bad(at + 16, "ASF object size out of range"))?;
        if object_size < 24 {
            return Err(bad(at + 16, "ASF object size is less than its header"));
        }
        let end = at
            .checked_add(object_size)
            .ok_or_else(|| bad(at, "ASF object end overflow"))?;
        if end > header_end {
            return Err(bad(at, "ASF object exceeds header bounds"));
        }
        let payload = data
            .get(at + 24..end)
            .ok_or_else(|| bad(at + 24, "truncated ASF object"))?;
        if object_guid == FILE_GUID {
            read_file_properties(payload, &mut out, at + 24, data.len())?;
        } else if object_guid == STREAM_GUID {
            if out.streams.len() >= MAX_STREAMS {
                return Err(bad(at, "ASF stream count exceeds limit"));
            }
            let stream = parse_stream(payload, at + 24)?;
            out.streams.push(stream);
        } else if object_guid == COMMENT_GUID {
            parse_content(payload, &mut out.tags, at + 24)?;
        } else if object_guid == EXT_STREAM_GUID {
            parse_extended_stream(payload, &mut out.streams, at + 24)?;
        }
        at = end;
    }
    if at != header_end {
        return Err(bad(at, "ASF object count does not fill header"));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn golden_has(json: &str, expected: &[&str]) -> bool {
        expected.iter().all(|field| json.contains(field))
    }

    fn header(id: [u8; 16], payload: &[u8]) -> Vec<u8> {
        let object_size = 24 + payload.len();
        let size = 30 + object_size;
        let mut bytes = HEADER_GUID.to_vec();
        bytes.extend(u64::try_from(size).unwrap().to_le_bytes());
        bytes.extend(1_u32.to_le_bytes());
        bytes.extend([1, 2]);
        bytes.extend(id);
        bytes.extend(u64::try_from(object_size).unwrap().to_le_bytes());
        bytes.extend(payload);
        bytes
    }

    #[test]
    fn parses_content_description_and_bounds_objects() {
        let mut content = vec![0; 10];
        content[0..2].copy_from_slice(&4_u16.to_le_bytes());
        content[2..4].copy_from_slice(&12_u16.to_le_bytes());
        content.extend("Hi".encode_utf16().flat_map(u16::to_le_bytes));
        content.extend("Author".encode_utf16().flat_map(u16::to_le_bytes));
        let bytes = header(COMMENT_GUID, &content);
        let parsed = parse(&bytes).expect("valid ASF header");
        assert_eq!(parsed.tags.get("title").map(String::as_str), Some("Hi"));
        assert_eq!(parsed.tags.get("author").map(String::as_str), Some("Author"));
        for len in 0..bytes.len() {
            assert!(parse(&bytes[..len]).is_err());
        }
        let mut bad_size = bytes;
        bad_size[16..24].copy_from_slice(&1000_u64.to_le_bytes());
        assert!(parse(&bad_size).is_err());
    }

    #[test]
    fn reference_asf_fixtures_report_stream_fields() {
        let audio = parse(include_bytes!("../tests/fixtures/asf/wma_v2_st_48k.wma")).expect("WMA ASF");
        let audio_golden = include_str!("../../../corpus/golden/fixtures-ffprobe/wma_v2_st_48k.wma.json");
        assert_eq!(audio.streams.len(), 1);
        assert_eq!(audio.streams[0].codec_name, Some("wmav2"));
        assert_eq!(
            (
                audio.streams[0].channels,
                audio.streams[0].sample_rate,
                audio.duration_ms
            ),
            (Some(2), Some(48_000), Some(200))
        );
        assert!(golden_has(
            audio_golden,
            &[
                "\"codec_name\": \"wmav2\"",
                "\"sample_rate\": \"48000\"",
                "\"channels\": 2"
            ]
        ));
        let mixed = parse(include_bytes!("../tests/fixtures/asf/wmv2_wma2_st_48k.wmv")).expect("WMV ASF");
        let mixed_golden = include_str!("../../../corpus/golden/fixtures-ffprobe/wmv2_wma2_st_48k.wmv.json");
        assert_eq!(mixed.streams.len(), 2);
        assert!(
            mixed
                .streams
                .iter()
                .any(|s| s.codec_name == Some("wmv2") && s.width == Some(64) && s.height == Some(36))
        );
        assert!(mixed.streams.iter().any(|s| s.codec_name == Some("wmav2")));
        assert!(golden_has(
            mixed_golden,
            &[
                "\"codec_name\": \"wmv2\"",
                "\"codec_name\": \"wmav2\"",
                "\"width\": 64",
                "\"height\": 36"
            ]
        ));
    }

    proptest::proptest! {
        #[test]
        fn random_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..2048)) {
            let _ = parse(&bytes);
        }
    }
}
