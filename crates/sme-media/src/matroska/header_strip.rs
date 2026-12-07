// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2003-2008 The FFmpeg Project
// Derived from: ffmpeg/libavformat/matroskadec.c @ 1041abdc962f
// Copyright (c) 2003-2008 The FFmpeg Project
// Copyright (c) Stratos Contributors. Modified: ported Matroska header stripping restoration.

//! Restores the `ContentCompSettings` prefix that Matroska header stripping removes from each frame.

use crate::limits::MAX_METADATA_BOX_SIZE;
use crate::malformed::{Malformed, Result};
use crate::source::{ByteSource, check_range};

/// FFmpeg rejects encoded packet data at 10,000,000 bytes before decoding a content encoding.
const MAX_ENCODED_FRAME_BYTES: usize = 9_999_999;
/// The track's `ContentCompSettings` is metadata, subject to the repository's 64 MiB whole-element bound.
const MAX_HEADER_PREFIX_BYTES: usize = 64 * 1024 * 1024;
/// Restored frame storage is bounded by the input packet limit plus the settings element limit.
const MAX_RESTORED_FRAME_BYTES: usize = MAX_ENCODED_FRAME_BYTES + MAX_HEADER_PREFIX_BYTES;

/// Per-track settings used by the header-stripping case of `matroska_decode_buffer`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeaderStripTrack {
    /// The bytes stored in `ContentCompSettings`.
    prefix: Vec<u8>,
}

impl HeaderStripTrack {
    pub(crate) fn prefix(&self) -> &[u8] {
        &self.prefix
    }

    pub(crate) fn restored_size(&self, frame_len: u32, offset: u64) -> Result<u32> {
        if self.prefix.is_empty() {
            return Ok(frame_len);
        }
        let size = usize::try_from(frame_len).map_err(|_| Malformed::new(offset, "packet size does not fit memory"))?;
        u32::try_from(restored_size(self, size, offset)?)
            .map_err(|_| Malformed::new(offset, "restored frame size exceeds the packet limit").into())
    }

    /// Retain the track's `ContentCompSettings`, enforcing the metadata element limit.
    pub fn from_content_comp_settings(settings: &[u8], offset: u64) -> Result<Self> {
        let max_prefix = usize::try_from(MAX_METADATA_BOX_SIZE)
            .map_err(|_| Malformed::new(offset, "header-strip prefix limit is not representable"))?;
        if settings.len() > max_prefix || settings.len() > MAX_HEADER_PREFIX_BYTES {
            return Err(Malformed::new(offset, "header-strip prefix exceeds the metadata limit").into());
        }
        let mut prefix = Vec::new();
        prefix
            .try_reserve_exact(settings.len())
            .map_err(|_| Malformed::new(offset, "cannot retain header-strip prefix"))?;
        prefix.extend_from_slice(settings);
        Ok(Self { prefix })
    }
}

/// Put a track's stripped header back before one encoded frame.
pub fn restore_frame(track: &HeaderStripTrack, frame: &[u8], offset: u64) -> Result<Vec<u8>> {
    let mut restored = frame_buffer(track, frame.len(), offset)?;
    restored
        .get_mut(track.prefix.len()..)
        .ok_or(Malformed::new(offset, "invalid restored frame range"))?
        .copy_from_slice(frame);
    Ok(restored)
}

/// Read the stored frame directly after its prefix, keeping only one frame allocation.
pub(crate) fn read_frame(
    track: &HeaderStripTrack,
    source: &mut dyn ByteSource,
    offset: u64,
    size: u32,
) -> Result<Vec<u8>> {
    // An empty settings element is a no-op in matroska_parse_content_encodings.
    if track.prefix.is_empty() {
        return crate::source::read_loadable(source, offset, u64::from(size));
    }
    check_range(source.len(), offset, u64::from(size))?;
    let size = usize::try_from(size).map_err(|_| Malformed::new(offset, "packet size does not fit memory"))?;
    let mut restored = frame_buffer(track, size, offset)?;
    source.read_exact_at(
        offset,
        restored
            .get_mut(track.prefix.len()..)
            .ok_or(Malformed::new(offset, "invalid restored frame range"))?,
    )?;
    Ok(restored)
}

fn restored_size(track: &HeaderStripTrack, frame_len: usize, offset: u64) -> Result<usize> {
    if frame_len > MAX_ENCODED_FRAME_BYTES {
        return Err(Malformed::new(offset, "header-stripped frame exceeds the packet limit").into());
    }
    let restored_len = track
        .prefix
        .len()
        .checked_add(frame_len)
        .ok_or_else(|| Malformed::new(offset, "restored frame size overflows"))?;
    if restored_len > MAX_RESTORED_FRAME_BYTES {
        return Err(Malformed::new(offset, "restored frame exceeds the size limit").into());
    }

    Ok(restored_len)
}

fn frame_buffer(track: &HeaderStripTrack, frame_len: usize, offset: u64) -> Result<Vec<u8>> {
    let restored_len = restored_size(track, frame_len, offset)?;
    let mut restored = Vec::new();
    restored
        .try_reserve_exact(restored_len)
        .map_err(|_| Malformed::new(offset, "cannot allocate restored frame"))?;
    restored.extend_from_slice(&track.prefix);
    restored.resize(restored_len, 0);
    Ok(restored)
}

#[cfg(test)]
mod tests {
    use super::{HeaderStripTrack, MAX_ENCODED_FRAME_BYTES, restore_frame};
    use crate::malformed::Error;

    #[test]
    fn restores_prefix_from_hand_built_track() {
        let track = HeaderStripTrack::from_content_comp_settings(b"stripped-header", 12).expect("valid settings");
        assert_eq!(
            restore_frame(&track, b"frame-data", 40).expect("within limit"),
            b"stripped-headerframe-data"
        );
    }

    #[test]
    fn empty_settings_leave_frame_bytes_unchanged() {
        let track = HeaderStripTrack::from_content_comp_settings(&[], 12).expect("empty settings");
        assert_eq!(
            restore_frame(&track, b"frame-data", 40).expect("within limit"),
            b"frame-data"
        );
    }

    #[test]
    fn frame_at_ffmpeg_packet_limit_is_rejected_with_its_offset() {
        let track = HeaderStripTrack::from_content_comp_settings(&[], 12).expect("empty settings");
        let frame = vec![0; MAX_ENCODED_FRAME_BYTES + 1];
        let error = restore_frame(&track, &frame, 0x1_234).expect_err("oversized packet");
        assert!(matches!(error, Error::Malformed(m) if m.offset == 0x1_234));
    }

    proptest::proptest! {
        #[test]
        fn random_track_settings_and_frames_restore_without_panicking(
            prefix in proptest::collection::vec(proptest::num::u8::ANY, 0..1024),
            frame in proptest::collection::vec(proptest::num::u8::ANY, 0..1024),
        ) {
            let track = HeaderStripTrack::from_content_comp_settings(&prefix, 0).expect("small settings");
            let restored = restore_frame(&track, &frame, 0).expect("small frame");
            let mut expected = prefix;
            expected.extend_from_slice(&frame);
            proptest::prop_assert_eq!(restored, expected);
        }
    }
}
