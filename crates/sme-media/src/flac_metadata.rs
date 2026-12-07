// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2001 Fabrice Bellard
// Copyright (c) Stratos Contributors. Modified: ported FLAC metadata block walk, 2026-10-26.
// Derived from: ffmpeg/libavformat/flacdec.c @ 1041abdc962f

//! Walks FLAC metadata blocks and parses STREAMINFO, Vorbis comments, and picture metadata.

use crate::flac_picture::{self, FlacPicture};
use crate::flac_streaminfo::{self, FlacStreamInfo};
use crate::malformed::Malformed;
use crate::tag_list::TagList;
use crate::vorbis_comment;

const MARKER: &[u8; 4] = b"fLaC";
const BLOCK_HEADER_BYTES: usize = 4;
const MAX_METADATA_BYTES: usize = 64 * 1024 * 1024;
const MAX_BLOCKS: usize = 1024;

/// One block's type, length, and last-block marker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FlacMetadataBlock {
    /// FLAC metadata block type (0 through 127).
    pub block_type: u8,
    /// Payload length in bytes.
    pub length: usize,
    /// Whether this is the final metadata block before audio frames.
    pub is_last: bool,
}

/// Metadata read before the first FLAC audio frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlacMetadata {
    /// Parsed STREAMINFO fields.
    pub streaminfo: FlacStreamInfo,
    /// Parsed tags from Vorbis comment blocks.
    pub tags: TagList,
    /// Parsed picture metadata and their source block indices.
    pub pictures: Vec<(usize, FlacPicture)>,
    /// Metadata block headers in input order.
    pub blocks: Vec<FlacMetadataBlock>,
    /// Byte offset of the first audio frame.
    pub audio_offset: usize,
}

/// Parse a raw FLAC marker and its metadata blocks. Inputs without a marker follow FFmpeg's no-header result.
pub fn parse(data: &[u8]) -> Result<Option<FlacMetadata>, Malformed> {
    if data.get(..MARKER.len()) != Some(MARKER.as_slice()) {
        return Ok(None);
    }
    let mut offset = MARKER.len();
    let mut streaminfo = None;
    let mut tags = TagList::default();
    let mut pictures = Vec::new();
    let mut blocks = Vec::new();
    let mut last = false;

    while !last {
        if blocks.len() >= MAX_BLOCKS {
            return Err(Malformed::new(offset as u64, "FLAC metadata block count exceeds limit"));
        }
        let header_end = offset
            .checked_add(BLOCK_HEADER_BYTES)
            .ok_or(Malformed::new(offset as u64, "FLAC metadata header offset overflow"))?;
        let header = data
            .get(offset..header_end)
            .ok_or(Malformed::new(offset as u64, "truncated FLAC metadata block header"))?;
        let first = header
            .first()
            .copied()
            .ok_or(Malformed::new(offset as u64, "empty FLAC metadata header"))?;
        let block_type = first & 0x7f;
        last = first & 0x80 != 0;
        let length = (usize::from(header.get(1).copied().unwrap_or(0)) << 16)
            | (usize::from(header.get(2).copied().unwrap_or(0)) << 8)
            | usize::from(header.get(3).copied().unwrap_or(0));
        let payload_start = header_end;
        let payload_end = payload_start.checked_add(length).ok_or(Malformed::new(
            payload_start as u64,
            "FLAC metadata block size overflow",
        ))?;
        if payload_end > MAX_METADATA_BYTES {
            return Err(Malformed::new(payload_start as u64, "FLAC metadata exceeds limit"));
        }
        let payload = data
            .get(payload_start..payload_end)
            .ok_or(Malformed::new(payload_start as u64, "truncated FLAC metadata block"))?;
        let block_index = blocks.len();
        blocks.push(FlacMetadataBlock {
            block_type,
            length,
            is_last: last,
        });

        match block_type {
            0 => {
                if block_index != 0 || streaminfo.is_some() || length != 34 {
                    return Err(Malformed::new(
                        offset as u64,
                        "invalid FLAC STREAMINFO block position or size",
                    ));
                }
                streaminfo = Some(flac_streaminfo::parse(payload)?);
            }
            4 => {
                if streaminfo.is_none() {
                    return Err(Malformed::new(offset as u64, "FLAC STREAMINFO must precede comments"));
                }
                if let Ok(comment) = vorbis_comment::parse(payload) {
                    for (key, value) in comment.tags.entries {
                        tags.set(&key, value);
                    }
                    tags.complete &= comment.tags.complete;
                } else {
                    tags.complete = false;
                }
            }
            6 => {
                if streaminfo.is_none() {
                    return Err(Malformed::new(offset as u64, "FLAC STREAMINFO must precede pictures"));
                }
                if let Some(picture) = flac_picture::parse(payload)? {
                    pictures.push((block_index, picture));
                }
            }
            1 | 2 | 3 | 5 => {
                if streaminfo.is_none() && block_type != 3 {
                    return Err(Malformed::new(
                        offset as u64,
                        "FLAC STREAMINFO must be the first metadata block",
                    ));
                }
            }
            _ if streaminfo.is_none() => {
                return Err(Malformed::new(
                    offset as u64,
                    "FLAC STREAMINFO must be the first metadata block",
                ));
            }
            _ => {}
        }
        offset = payload_end;
    }

    let streaminfo = streaminfo.ok_or(Malformed::new(MARKER.len() as u64, "FLAC STREAMINFO block not found"))?;
    Ok(Some(FlacMetadata {
        streaminfo,
        tags,
        pictures,
        blocks,
        audio_offset: offset,
    }))
}

#[cfg(test)]
mod tests {
    use super::parse;

    const FLAC: &[u8] = include_bytes!("../tests/fixtures/audio_flac.flac");
    const COVER: &[u8] = include_bytes!("../tests/fixtures/flac/flac_png_cover.flac");

    #[test]
    fn flac_metadata_and_tags_match_ffprobe_fixtures() {
        let parsed = parse(FLAC).expect("valid FLAC").expect("marker");
        assert_eq!(
            (
                parsed.streaminfo.sample_rate,
                parsed.streaminfo.channels,
                parsed.streaminfo.bits_per_sample
            ),
            (8_000, 1, 16)
        );
        assert_eq!(parsed.streaminfo.total_samples, 1_600);
        assert_eq!(
            parsed.tags.entries,
            [("encoder".to_owned(), "Lavf62.12.103".to_owned())]
        );
        assert_eq!(
            parsed.blocks.iter().map(|block| block.block_type).collect::<Vec<_>>(),
            [0, 4, 1]
        );
        assert!(parsed.blocks.last().is_some_and(|block| block.is_last));
        assert!(parsed.audio_offset < FLAC.len());
    }

    #[test]
    fn cover_picture_metadata_is_linked_to_its_block() {
        let parsed = parse(COVER).expect("valid FLAC").expect("marker");
        let (block_index, picture) = parsed.pictures.first().expect("cover picture");
        assert_eq!(parsed.blocks.get(*block_index).map(|block| block.block_type), Some(6));
        assert_eq!(
            (
                picture.type_name,
                picture.mime_type.as_str(),
                picture.width,
                picture.height
            ),
            ("Other", "image/png", 32, 32)
        );
        assert_eq!(parsed.streaminfo.sample_rate, 44_100);
        assert_eq!(parsed.tags.entries.iter().find(|(key, _)| key == "title"), None);
    }

    #[test]
    fn truncated_and_mutated_metadata_is_rejected_or_has_no_header() {
        let metadata_end = parse(FLAC).expect("valid FLAC").expect("marker").audio_offset;
        for length in 4..metadata_end {
            assert!(parse(FLAC.get(..length).unwrap_or_default()).is_err());
        }
        let mut invalid = FLAC.to_vec();
        invalid.get_mut(..4).expect("marker").copy_from_slice(b"NOPE");
        assert!(
            parse(&invalid)
                .expect("no marker is an ordinary no-header result")
                .is_none()
        );
        invalid.copy_from_slice(FLAC);
        invalid[4] = 0x84;
        assert!(parse(&invalid).is_err());
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_flac_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..4096)) {
            let _ = parse(&bytes);
        }
    }
}
