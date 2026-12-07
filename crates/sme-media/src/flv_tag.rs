// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.
// Copyright (c) 2003 The FFmpeg Project
// Copyright (c) 2006 The FFmpeg Project
// Derived from: ffmpeg/libavformat/flvdec.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/flv.h @ 1041abdc962f
// Modified: ported FLV tag header, audio/video flags and legacy packet-header sizing.

//! Reads FLV file and tag headers without interpreting AMF metadata.

use crate::malformed::{Error, Malformed, Result};

/// Largest tag data payload accepted by this reader (24-bit FLV data-size limit).
pub const MAX_TAG_DATA_SIZE: usize = 0x00ff_ffff;
/// Maximum number of tags walked from one input buffer, preventing excessive tag-vector growth.
pub const MAX_TAG_COUNT: usize = 1_000_000;

const TAG_AUDIO: u8 = 8;
const TAG_VIDEO: u8 = 9;

/// Parsed FLV file header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FlvHeader {
    /// FLV file-format version byte.
    pub version: u8,
    /// Whether the file header advertises audio tags.
    pub has_audio: bool,
    /// Whether the file header advertises video tags.
    pub has_video: bool,
    /// Byte offset where the first PreviousTagSize field begins.
    pub data_offset: u32,
}

/// Audio flag fields in a legacy FLV audio tag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioFlags {
    /// Four-bit legacy sound codec identifier.
    pub codec_id: u8,
    /// Encoded sample-rate selector from the audio flags byte.
    pub sample_rate_code: u8,
    /// Encoded sample-size selector from the audio flags byte.
    pub sample_size_code: u8,
    /// Whether the audio flags mark two channels.
    pub stereo: bool,
    /// AAC packet type, present for AAC tags only.
    pub aac_packet_type: Option<u8>,
}

/// Video flag fields in a legacy FLV video tag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VideoFlags {
    /// Four-bit legacy frame type (1 denotes keyframe).
    pub frame_type: u8,
    /// Four-bit legacy codec identifier.
    pub codec_id: u8,
    /// AVC packet type, present for AVC tags only.
    pub avc_packet_type: Option<u8>,
}

/// One parsed tag. `data_size` includes codec headers stored in the tag body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FlvTag {
    /// FLV tag type (audio 8, video 9, script data 18).
    pub tag_type: u8,
    /// Number of bytes in the tag body, including codec headers.
    pub data_size: u32,
    /// 32-bit millisecond timestamp from the tag header.
    pub timestamp_ms: u32,
    /// Byte position of the tag header in the input.
    pub file_offset: usize,
    /// Parsed legacy audio flags, when this is an audio tag.
    pub audio: Option<AudioFlags>,
    /// Parsed legacy video flags, when this is a video tag.
    pub video: Option<VideoFlags>,
    /// Decoded media bytes after legacy AAC/AVC packet headers; codec configuration tags have no packet.
    pub packet_size: Option<u32>,
}

/// Parses the FLV header and all tags, validating every PreviousTagSize field.
pub fn parse(data: &[u8]) -> Result<(FlvHeader, Vec<FlvTag>)> {
    let header_bytes = data
        .get(..9)
        .ok_or_else(|| Error::Malformed(Malformed::new(data.len() as u64, "truncated FLV header")))?;
    if header_bytes.get(..3) != Some(b"FLV") {
        return Err(Malformed::new(0, "invalid FLV signature").into());
    }
    let version = *header_bytes
        .get(3)
        .ok_or_else(|| Error::Malformed(Malformed::new(3, "truncated FLV version")))?;
    let flags = *header_bytes
        .get(4)
        .ok_or_else(|| Error::Malformed(Malformed::new(4, "truncated FLV flags")))?;
    let offset = read_u32(header_bytes, 5)?;
    let data_offset =
        usize::try_from(offset).map_err(|_| Error::Malformed(Malformed::new(5, "FLV data offset out of range")))?;
    let first_tag = data_offset
        .checked_add(4)
        .ok_or_else(|| Error::Malformed(Malformed::new(5, "FLV data offset overflow")))?;
    if first_tag > data.len() {
        return Err(Malformed::new(5, "FLV data offset past end").into());
    }
    if data.get(data_offset..first_tag) != Some(&[0, 0, 0, 0]) {
        return Err(Malformed::new(data_offset as u64, "invalid FLV PreviousTagSize0").into());
    }
    let header = FlvHeader {
        version,
        has_audio: flags & 0x04 != 0,
        has_video: flags & 0x01 != 0,
        data_offset: offset,
    };
    let mut tags = Vec::new();
    let mut position = first_tag;
    while position < data.len() {
        if tags.len() >= MAX_TAG_COUNT {
            return Err(Malformed::new(position as u64, "FLV tag count exceeds limit").into());
        }
        let header_end = position
            .checked_add(11)
            .ok_or_else(|| Error::Malformed(Malformed::new(position as u64, "FLV tag header overflow")))?;
        let tag_header = data
            .get(position..header_end)
            .ok_or_else(|| Error::Malformed(Malformed::new(position as u64, "truncated FLV tag header")))?;
        let tag_type = *tag_header
            .first()
            .ok_or_else(|| Error::Malformed(Malformed::new(position as u64, "empty FLV tag header")))?
            & 0x1f;
        let data_size = read_u24(tag_header, 1)?;
        let timestamp_high = *tag_header
            .get(7)
            .ok_or_else(|| Error::Malformed(Malformed::new(position as u64 + 7, "truncated FLV timestamp")))?;
        let timestamp = read_u24(tag_header, 4)? | (u32::from(timestamp_high) << 24);
        let size = usize::try_from(data_size)
            .map_err(|_| Error::Malformed(Malformed::new(position as u64 + 1, "FLV tag size out of range")))?;
        if size > MAX_TAG_DATA_SIZE {
            return Err(Malformed::new(position as u64 + 1, "FLV tag exceeds size limit").into());
        }
        let body_end = header_end
            .checked_add(size)
            .ok_or_else(|| Error::Malformed(Malformed::new(position as u64, "FLV tag body overflow")))?;
        let tag_end = body_end
            .checked_add(4)
            .ok_or_else(|| Error::Malformed(Malformed::new(position as u64, "FLV tag end overflow")))?;
        let body = data
            .get(header_end..body_end)
            .ok_or_else(|| Error::Malformed(Malformed::new(header_end as u64, "truncated FLV tag body")))?;
        let previous_size = read_u32(data, body_end)?;
        let expected_previous_size = u32::try_from(size + 11)
            .map_err(|_| Error::Malformed(Malformed::new(body_end as u64, "FLV PreviousTagSize out of range")))?;
        if previous_size != expected_previous_size {
            return Err(Malformed::new(body_end as u64, "FLV PreviousTagSize mismatch").into());
        }
        let (audio, video, packet_size) = match tag_type {
            TAG_AUDIO => parse_audio(body, position)?,
            TAG_VIDEO => parse_video(body, position)?,
            _ => (None, None, None),
        };
        tags.push(FlvTag {
            tag_type,
            data_size,
            timestamp_ms: timestamp,
            file_offset: position,
            audio,
            video,
            packet_size,
        });
        position = tag_end;
    }
    Ok((header, tags))
}

fn parse_audio(body: &[u8], offset: usize) -> Result<(Option<AudioFlags>, Option<VideoFlags>, Option<u32>)> {
    let first = body
        .first()
        .copied()
        .ok_or_else(|| Error::Malformed(Malformed::new(offset as u64 + 11, "empty FLV audio tag")))?;
    let codec_id = first >> 4;
    let aac_packet_type = if codec_id == 10 {
        Some(
            *body
                .get(1)
                .ok_or_else(|| Error::Malformed(Malformed::new(offset as u64 + 12, "truncated FLV AAC header")))?,
        )
    } else {
        None
    };
    let overhead = if codec_id == 10 { 2 } else { 1 };
    let packet_size =
        if aac_packet_type == Some(0) || body.len() <= overhead {
            None
        } else {
            Some(u32::try_from(body.len().saturating_sub(overhead)).map_err(|_| {
                Error::Malformed(Malformed::new(offset as u64 + 11, "FLV audio packet size out of range"))
            })?)
        };
    Ok((
        Some(AudioFlags {
            codec_id,
            sample_rate_code: (first >> 2) & 0x03,
            sample_size_code: (first >> 1) & 0x01,
            stereo: first & 0x01 != 0,
            aac_packet_type,
        }),
        None,
        packet_size,
    ))
}

fn parse_video(body: &[u8], offset: usize) -> Result<(Option<AudioFlags>, Option<VideoFlags>, Option<u32>)> {
    let first = body
        .first()
        .copied()
        .ok_or_else(|| Error::Malformed(Malformed::new(offset as u64 + 11, "empty FLV video tag")))?;
    let codec_id = first & 0x0f;
    let avc_packet_type = if codec_id == 7 {
        Some(
            *body
                .get(1)
                .ok_or_else(|| Error::Malformed(Malformed::new(offset as u64 + 12, "truncated FLV AVC header")))?,
        )
    } else {
        None
    };
    let overhead = if codec_id == 7 { 5 } else { 1 };
    let packet_size =
        if avc_packet_type == Some(0) || body.len() <= overhead {
            None
        } else {
            Some(u32::try_from(body.len().saturating_sub(overhead)).map_err(|_| {
                Error::Malformed(Malformed::new(offset as u64 + 11, "FLV video packet size out of range"))
            })?)
        };
    Ok((
        None,
        Some(VideoFlags {
            frame_type: first >> 4,
            codec_id,
            avc_packet_type,
        }),
        packet_size,
    ))
}

fn read_u24(data: &[u8], offset: usize) -> Result<u32> {
    let end = offset
        .checked_add(3)
        .ok_or_else(|| Error::Malformed(Malformed::new(offset as u64, "FLV field bounds overflow")))?;
    let bytes = data
        .get(offset..end)
        .ok_or_else(|| Error::Malformed(Malformed::new(offset as u64, "truncated FLV 24-bit field")))?;
    let a = u32::from(
        *bytes
            .first()
            .ok_or_else(|| Error::Malformed(Malformed::new(offset as u64, "truncated FLV field")))?,
    );
    let b = u32::from(
        *bytes
            .get(1)
            .ok_or_else(|| Error::Malformed(Malformed::new(offset as u64 + 1, "truncated FLV field")))?,
    );
    let c = u32::from(
        *bytes
            .get(2)
            .ok_or_else(|| Error::Malformed(Malformed::new(offset as u64 + 2, "truncated FLV field")))?,
    );
    Ok((a << 16) | (b << 8) | c)
}

fn read_u32(data: &[u8], offset: usize) -> Result<u32> {
    let end = offset
        .checked_add(4)
        .ok_or_else(|| Error::Malformed(Malformed::new(offset as u64, "FLV field bounds overflow")))?;
    let bytes = data
        .get(offset..end)
        .ok_or_else(|| Error::Malformed(Malformed::new(offset as u64, "truncated FLV 32-bit field")))?;
    let array: [u8; 4] = bytes
        .try_into()
        .map_err(|_| Error::Malformed(Malformed::new(offset as u64, "invalid FLV 32-bit field")))?;
    Ok(u32::from_be_bytes(array))
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn fixture_tags_match_ffprobe_packets() {
        let bytes = include_bytes!("../tests/fixtures/flv/flv_h264_aac.flv");
        let (header, tags) = parse(bytes).expect("valid fixture");
        assert_eq!(
            header,
            FlvHeader {
                version: 1,
                has_audio: true,
                has_video: true,
                data_offset: 9
            }
        );
        let packets: Vec<_> = tags
            .iter()
            .filter_map(|tag| {
                tag.packet_size
                    .map(|size| (tag.tag_type, size, tag.timestamp_ms, tag.file_offset))
            })
            .collect();
        assert_eq!(
            packets,
            [
                (8, 524, 0, 407),
                (9, 1323, 128, 948),
                (8, 384, 128, 2291),
                (9, 12, 228, 2692),
                (8, 228, 256, 2724)
            ]
        );
        assert_eq!(
            tags.get(1).and_then(|tag| tag.video).map(|flags| (
                flags.frame_type,
                flags.codec_id,
                flags.avc_packet_type
            )),
            Some((1, 7, Some(0)))
        );
        assert_eq!(
            tags.get(2)
                .and_then(|tag| tag.audio)
                .map(|flags| (flags.codec_id, flags.aac_packet_type)),
            Some((10, Some(0)))
        );
    }

    #[test]
    fn truncated_and_mutated_headers_are_malformed() {
        let bytes = include_bytes!("../tests/fixtures/flv/flv_h264_aac.flv");
        for length in 0..13 {
            assert!(parse(&bytes[..length]).is_err());
        }
        assert!(parse(&bytes[..13]).is_ok());
        let mut mutated = bytes.to_vec();
        mutated[14] = 0xff;
        assert!(parse(&mutated).is_err());
    }

    proptest! {
        #[test]
        fn random_flv_bytes_never_panic(data in proptest::collection::vec(any::<u8>(), 0..4096)) {
            let _ = parse(&data);
        }
    }
}
