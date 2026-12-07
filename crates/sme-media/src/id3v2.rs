// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.
// Copyright (c) 2003 Fabrice Bellard
// Derived from: ffmpeg/libavformat/id3v2.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/id3v2.h @ 1041abdc962f
// Modified: ported ID3v2.3/v2.4 tag and frame headers and sync-safe sizes; the text frames are read by `mp3::id3`.

//! The frame walker of an ID3v2.3/2.4 tag (header, extended header, bounded frame views). The one reader of tag *text* is
//! `mp3::id3`; this module only hands out frames, for `id3v2_apic`.

use crate::malformed::{Malformed, Result};

/// Largest ID3 tag accepted by this reader to bound frame storage and unsynchronisation work.
pub const MAX_TAG_SIZE: usize = 16 * 1024 * 1024;
/// Maximum number of ID3 frames walked from one tag.
pub const MAX_FRAME_COUNT: usize = 100_000;

/// A frame's identifier, stored payload, and format flags.
#[derive(Debug, Clone, Copy)]
pub struct Frame<'a> {
    /// Four-byte ID3v2.3 or ID3v2.4 frame identifier.
    pub id: &'a str,
    /// Stored bytes; callers must handle unsynchronisation and format flags.
    pub payload: &'a [u8],
    /// Frame format flags.
    pub flags: u8,
    /// Global tag flags.
    pub tag_flags: u8,
    /// ID3 major version.
    pub version: u8,
}

/// Checks the header of the ID3v2.3 or ID3v2.4 tag at the start of `data` and returns its bounded frame views, for
/// readers that need frames the text reader (`mp3::id3`) does not hand out (the pictures of `id3v2_apic`).
pub fn frames(data: &[u8]) -> Result<Vec<Frame<'_>>> {
    if data.get(..3) != Some(b"ID3".as_slice()) {
        return Err(Malformed::new(0, "invalid ID3 signature").into());
    }
    let version = *data.get(3).ok_or(Malformed::new(3, "truncated ID3 version"))?;
    if !matches!(version, 3 | 4) {
        return Err(Malformed::new(3, "unsupported ID3 version").into());
    }
    let flags = *data.get(5).ok_or(Malformed::new(5, "truncated ID3 flags"))?;
    let size = usize::try_from(syncsafe(
        data.get(6..10).ok_or(Malformed::new(6, "truncated ID3 size"))?,
        6,
    )?)
    .map_err(|_| Malformed::new(6, "ID3 size out of range"))?;
    if size > MAX_TAG_SIZE {
        return Err(Malformed::new(6, "ID3 tag exceeds limit").into());
    }
    let end = 10usize
        .checked_add(size)
        .ok_or(Malformed::new(6, "ID3 bounds overflow"))?;
    // The footer (flag 0x10) is outside the tag size, so the body needs no trimming.
    let body = data.get(10..end).ok_or(Malformed::new(10, "truncated ID3 tag"))?;
    let mut pos = 0usize;
    if flags & 0x40 != 0 {
        let ext = usize::try_from(syncsafe(
            body.get(..4).ok_or(Malformed::new(10, "truncated extended header"))?,
            10,
        )?)
        .map_err(|_| Malformed::new(10, "extended header size"))?;
        pos = ext
            .checked_add(if version == 3 { 4 } else { 0 })
            .ok_or(Malformed::new(10, "extended header overflow"))?;
    }
    let mut result = Vec::new();
    while pos < body.len() {
        let Some(header) = body.get(pos..pos.saturating_add(10)) else {
            break;
        };
        if header.get(..4) == Some(&[0, 0, 0, 0]) {
            break;
        }
        if result.len() >= MAX_FRAME_COUNT {
            return Err(Malformed::new(10, "ID3 frame count exceeds limit").into());
        }
        let id = std::str::from_utf8(header.get(..4).ok_or(Malformed::new(10, "frame id"))?)
            .map_err(|_| Malformed::new(10, "invalid frame id"))?;
        let raw = header.get(4..8).ok_or(Malformed::new(10, "frame size"))?;
        let n = if version == 3 {
            u32::from_be_bytes(raw.try_into().map_err(|_| Malformed::new(10, "frame size"))?)
        } else {
            syncsafe(raw, 10)?
        };
        let start = pos.checked_add(10).ok_or(Malformed::new(10, "frame overflow"))?;
        let finish = start
            .checked_add(usize::try_from(n).map_err(|_| Malformed::new(10, "frame size"))?)
            .ok_or(Malformed::new(10, "frame overflow"))?;
        let payload = body.get(start..finish).ok_or(Malformed::new(10, "truncated frame"))?;
        let frame_flags = *header.get(9).ok_or(Malformed::new(10, "frame flags"))?;
        result.push(Frame {
            id,
            payload,
            flags: frame_flags,
            tag_flags: flags,
            version,
        });
        pos = finish;
    }
    Ok(result)
}

fn syncsafe(data: &[u8], offset: u64) -> Result<u32> {
    if data.len() != 4 {
        return Err(Malformed::new(offset, "ID3 sync-safe size must have four bytes").into());
    }
    let mut value = 0u32;
    for byte in data {
        if byte & 0x80 != 0 {
            return Err(Malformed::new(offset, "invalid ID3 sync-safe size").into());
        }
        value = (value << 7) | u32::from(*byte);
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn v24_footer_is_outside_the_tag_size() {
        // The 10-byte footer follows the tag size (upstream/ffmpeg/libavformat/id3v2.c, ff_id3v2_tag_len
        // and the footer skip at its id3v2_parse end), so the last frame is intact.
        let bytes = include_bytes!("../tests/fixtures/mp3/id3v2_4_footer.mp3");
        assert_eq!(frames(bytes).expect("frames with footer").len(), 3);
    }

    #[test]
    fn fixture_frames_are_listed_in_order() {
        let bytes = include_bytes!("../tests/fixtures/id3v2_3.mp3");
        let ids: Vec<&str> = frames(bytes).expect("frames").iter().map(|f| f.id).collect();
        assert_eq!(ids.get(..3), Some(["TIT2", "TPE1", "TALB"].as_slice()));
    }

    #[test]
    fn syncsafe_sizes() {
        assert_eq!(syncsafe(&[0, 0, 1, 0], 0).expect("syncsafe"), 128);
        assert!(syncsafe(&[0, 0, 0x80, 0], 0).is_err());
    }

    #[test]
    fn truncated_and_mutated_tags_are_malformed() {
        let bytes = include_bytes!("../tests/fixtures/id3v2_3.mp3");
        for length in 0..10 {
            assert!(frames(&bytes[..length]).is_err());
        }
        let mut mutated = bytes.to_vec();
        mutated[6] |= 0x80;
        assert!(frames(&mutated).is_err());
    }

    proptest! {
        #[test]
        fn random_id3_never_panics(data in proptest::collection::vec(any::<u8>(), 0..2048)) {
            let _ = frames(&data);
        }
    }
}
