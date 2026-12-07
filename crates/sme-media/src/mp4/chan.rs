// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2011 Justin Ruggles
// Copyright (c) Stratos Contributors. Modified: parse MOV channel layouts, 2026-10-25.
// Derived from: ffmpeg/libavformat/mov_chan.c @ 1041abdc962f

//! QuickTime `chan` layout tags and channel bitmaps for MP4/MOV audio tracks.

use super::chan_tags::MOV_CH_LAYOUT_MAP;
use crate::channel_layout;
use crate::malformed::{Error, Malformed, Result};

/// A `chan` box has at most 64 twenty-byte channel descriptions plus its 16-byte header.
const MAX_CHAN_BOX_BYTES: usize = 16 + 64 * 20;
const USE_BITMAP: u32 = 1 << 16;

/// Canonical channel mask and count decoded from a MOV `chan` box.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChannelLayout {
    /// FFmpeg-compatible native channel bitmask.
    pub mask: u64,
    /// Number of set channel positions.
    pub channels: u8,
    /// ffprobe's text for a layout that is not a named native one (a custom order, or a mask it only lists).
    pub custom: Option<&'static str>,
}

impl ChannelLayout {
    /// The name ffprobe prints for the layout: that of the native layout FFmpeg's table gives the mask
    /// (`channel_layout_map`); `None` for a mask it only describes as a list of channels.
    pub fn ffprobe_name(self) -> Option<&'static str> {
        self.custom.or_else(|| channel_layout::named(self.mask))
    }
}

/// Parses an MP4 `chan` box payload, including its four-byte version and flags prefix.
pub fn parse_chan_box(bytes: &[u8], declared_channels: Option<u8>) -> Result<ChannelLayout> {
    if bytes.len() > MAX_CHAN_BOX_BYTES {
        return Err(malformed(MAX_CHAN_BOX_BYTES, "chan box exceeds limit"));
    }
    if bytes.len() < 16 {
        return Err(malformed(bytes.len(), "truncated chan box"));
    }
    let layout_tag = read_u32(bytes, 4)?;
    let bitmap = read_u32(bytes, 8)?;
    let descriptions = read_u32(bytes, 12)?;
    if descriptions > 64 {
        return Err(malformed(12, "too many channel descriptions"));
    }
    let descriptions_bytes = usize::try_from(descriptions)
        .ok()
        .and_then(|n| n.checked_mul(20))
        .ok_or_else(|| malformed(12, "channel description size overflow"))?;
    let expected_size = 16usize
        .checked_add(descriptions_bytes)
        .ok_or_else(|| malformed(12, "channel description size overflow"))?;
    if bytes.len() != expected_size {
        return Err(malformed(12, "chan description size mismatch"));
    }
    if descriptions != 0 {
        return Err(Error::Unsupported("explicit channel descriptions"));
    }

    if layout_tag == USE_BITMAP {
        if bitmap >= 0x40000 {
            return Err(malformed(8, "unsupported channel bitmap bits"));
        }
        let channels = u8::try_from(bitmap.count_ones()).map_err(|_| malformed(8, "too many bitmap channels"))?;
        if declared_channels.is_some_and(|count| count != channels) {
            return Err(malformed(8, "bitmap channel count mismatch"));
        }
        return Ok(ChannelLayout {
            mask: u64::from(bitmap),
            channels,
            custom: None,
        });
    }
    // The other tags name their channels in order (`mov_get_channel_layout`); the layout is the native one only when the
    // channels come in the native order (`av_channel_layout_retype` with the canonical flag), else it is custom.
    if layout_tag & 0xffff != 0 {
        let count = (layout_tag & 0xffff) as u8;
        if bitmap != 0 || declared_channels.is_some_and(|declared| declared != count) {
            return Err(malformed(4, "invalid chan fields for a layout tag"));
        }
        return layout_of_tag(layout_tag).ok_or(Error::Unsupported("MOV channel layout tag"));
    }
    Err(Error::Unsupported("MOV channel layout tag"))
}

/// The layout a tag of `mov_ch_layout_map` names (`mov_get_channel_layout`): the native layout when its channels are in the
/// native order and each has a native position (`av_channel_layout_retype`, canonical), else the custom layout of the tag's
/// order, which ffprobe describes as `N channels (FC+FL+FR)`. A channel without a name here (the two TMH tags) is left to ffprobe.
fn layout_of_tag(tag: u32) -> Option<ChannelLayout> {
    let (_, ids, description) = MOV_CH_LAYOUT_MAP.iter().find(|(known, ..)| *known == tag)?;
    let channels = u8::try_from(ids.len()).ok()?;
    let mut mask = 0u64;
    let mut native = true;
    for &id in *ids {
        // `masked_description`: a channel id from 0 to 62 above every one before it.
        match u32::try_from(id).ok().filter(|&id| id < 63) {
            Some(id) if mask < 1u64 << id => mask |= 1u64 << id,
            _ => native = false,
        }
    }
    if native && channel_layout::named(mask).is_some() {
        return Some(ChannelLayout {
            mask,
            channels,
            custom: None,
        });
    }
    // Not a named native layout: the description is ffprobe's text (an unnamed native mask is described the same way).
    (!description.is_empty()).then_some(ChannelLayout {
        mask: if native { mask } else { 0 },
        channels,
        custom: Some(description),
    })
}

fn read_u32(bytes: &[u8], offset: usize) -> Result<u32> {
    bytes
        .get(offset..offset.saturating_add(4))
        .and_then(|part| <[u8; 4]>::try_from(part).ok())
        .map(u32::from_be_bytes)
        .ok_or_else(|| malformed(offset, "truncated chan box"))
}

fn malformed(offset: usize, reason: &'static str) -> Error {
    Error::Malformed(Malformed::new(u64::try_from(offset).unwrap_or(u64::MAX), reason))
}

#[cfg(test)]
mod tests {
    use super::*;

    const STEREO: &[u8] = include_bytes!("../../tests/fixtures/chan/stereo.mov");
    const SURROUND_51: &[u8] = include_bytes!("../../tests/fixtures/chan/surround51.mov");

    fn chan_payload(file: &[u8]) -> &[u8] {
        let Some(tag) = file.windows(4).position(|w| w == b"chan") else {
            return &[];
        };
        let Some(size_bytes) = tag.checked_sub(4).and_then(|start| file.get(start..tag)) else {
            return &[];
        };
        let Ok(size_bytes) = <[u8; 4]>::try_from(size_bytes) else {
            return &[];
        };
        let size = usize::try_from(u32::from_be_bytes(size_bytes)).unwrap_or(0);
        let start = tag.saturating_add(4);
        let end = tag.saturating_sub(4).saturating_add(size);
        file.get(start..end).unwrap_or(&[])
    }

    #[test]
    fn generated_stereo_tag_and_51_bitmap_match_ffprobe() {
        let stereo = parse_chan_box(chan_payload(STEREO), Some(2)).expect("stereo chan should parse");
        assert_eq!((stereo.channels, stereo.ffprobe_name()), (2, Some("stereo")));
        let surround = parse_chan_box(chan_payload(SURROUND_51), Some(6)).expect("5.1 chan should parse");
        assert_eq!((surround.channels, surround.ffprobe_name()), (6, Some("5.1")));
    }

    /// The layout tags the reference muxer writes for 5.1(side) (MPEG 5.1 A) and quad, and a bitmap for 7.1 and 6.0(front)
    ///; ffprobe prints these names.
    #[test]
    fn tags_and_bitmaps_name_the_layouts_ffprobe_prints() {
        let chan = |tag: u32, bitmap: u32| {
            let mut bytes = vec![0u8; 4];
            bytes.extend(tag.to_be_bytes());
            bytes.extend(bitmap.to_be_bytes());
            bytes.extend(0u32.to_be_bytes());
            bytes
        };
        for (tag, bitmap, channels, name) in [
            ((121 << 16) | 6, 0, 6, "5.1(side)"),
            ((108 << 16) | 4, 0, 4, "quad"),
            (USE_BITMAP, 0x63f, 8, "7.1"),
            (USE_BITMAP, 0x6c3, 6, "6.0(front)"),
            (USE_BITMAP, 0x137, 6, "hexagonal"),
            (USE_BITMAP, 0xff, 8, "7.1(wide)"),
        ] {
            let layout = parse_chan_box(&chan(tag, bitmap), Some(channels)).expect("a layout");
            assert_eq!(
                (layout.channels, layout.ffprobe_name()),
                (channels, Some(name)),
                "{tag:#x}"
            );
        }
        // L R C Ls Rs LFE (MPEG 5.1 C) is not in the native order: ffprobe describes the custom layout.
        let custom = parse_chan_box(&chan((123 << 16) | 6, 0), Some(6)).expect("a custom layout");
        assert_eq!(custom.ffprobe_name(), Some("6 channels (FL+FC+FR+SL+SR+LFE)"));
        let ambisonic = parse_chan_box(&chan((107 << 16) | 4, 0), Some(4)).expect("an ambisonic layout");
        assert_eq!(ambisonic.ffprobe_name(), Some("4 channels (AMBI0+AMBI3+AMBI1+AMBI2)"));
        // The TMH tags hold channels this reader has no name for.
        assert!(parse_chan_box(&chan((145 << 16) | 16, 0), Some(16)).is_err());
        // A tag whose channel count is not the entry's, and a tag the table does not hold.
        assert!(parse_chan_box(&chan((121 << 16) | 6, 0), Some(5)).is_err());
        assert!(parse_chan_box(&chan((9999 << 16) | 6, 0), Some(6)).is_err());
    }

    #[test]
    fn every_tag_of_the_table_has_as_many_channels_as_its_low_half_says() {
        for (tag, ids, _) in MOV_CH_LAYOUT_MAP {
            assert_eq!((tag & 0xffff) as usize, ids.len(), "{tag:#x}");
        }
        assert_eq!(MOV_CH_LAYOUT_MAP.len(), 82);
    }

    #[test]
    fn truncation_and_bitmap_count_mismatch_are_rejected() {
        let payload = chan_payload(SURROUND_51);
        assert!(parse_chan_box(&payload[..15], Some(6)).is_err());
        assert!(parse_chan_box(payload, Some(2)).is_err());
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_chan_boxes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = parse_chan_box(&bytes, None);
        }
    }
}
