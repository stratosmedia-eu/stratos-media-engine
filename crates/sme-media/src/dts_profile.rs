// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2004 Gildas Bazin
// Copyright (C) 2004 Benjamin Zores
// Copyright (C) 2006 Benjamin Larsson
// Copyright (C) 2007 Konstantin Shishkov
// Copyright (C) 2016 foo86
// Copyright (c) Stratos Contributors. Modified: safe DTS profile classification, 2026-10-26.
// Derived from: ffmpeg/libavcodec/dca_parser.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/dca_core.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/dca_syncwords.h @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/profiles.c @ 1041abdc962f

//! DTS core and extension profile names and bitrate reporting.

use crate::dts_exss::ExssHeader;
use crate::dts_header::{self, DtsHeader};

const EXSS_XBR: u16 = 0x020;
const EXSS_XXCH: u16 = 0x040;
const EXSS_X96: u16 = 0x080;
const EXSS_XLL: u16 = 0x200;
const EXSS_MASK: u16 = 0xff0;
const CORE_SYNC_XCH: u32 = 0x5a5a_5a5a;
const CORE_SYNC_XXCH: u32 = 0x4700_4a03;
const CORE_SYNC_X96: u32 = 0x1d95_f262;
const CORE_HEADER_BYTES: usize = 18;

/// Returns FFmpeg's profile name for a DTS core with an optional parsed EXSS header.
pub fn profile(core: &[u8], exss: Option<&ExssHeader>) -> Option<&'static str> {
    let header = dts_header::parse(core).ok()?;
    if let Some(asset) = exss.and_then(|header| header.assets.first()) {
        // `dca_parse_params` names DTS Express only for a frame that starts with the extension substream (no core);
        // after a core an LBR asset leaves the core's profile, so it is not tested here.
        if asset.extension_mask & EXSS_XLL != 0 {
            return Some("DTS-HD MA");
        }
        if asset.extension_mask & (EXSS_XBR | EXSS_XXCH | EXSS_X96) != 0 {
            return Some("DTS-HD HRA");
        }
    }
    Some(core_profile(core, &header))
}

/// Returns FFmpeg's reported bit rate: a present EXSS coding component forces zero.
pub fn reported_bit_rate(core: &[u8], exss: Option<&ExssHeader>) -> Option<u32> {
    let header = dts_header::parse(core).ok()?;
    let has_exss_extension =
        exss.is_some_and(|parsed| parsed.assets.iter().any(|asset| asset.extension_mask & EXSS_MASK != 0));
    if has_exss_extension { Some(0) } else { header.bit_rate }
}

fn core_profile(core: &[u8], header: &DtsHeader) -> &'static str {
    if !header.extension_audio_present {
        return "DTS";
    }
    match read_bits_at(core, 80, 3) {
        Some(0) => "DTS-ES",
        Some(2) => "DTS 96/24",
        Some(6) => "DTS-ES",
        _ => "DTS",
    }
}

/// Finds a core extension sync word by scanning aligned words backward from the core frame end.
///
/// The extension type values are XCH = 0, X96 = 2, and XXCH = 6, as in `parse_optional_info`.
pub fn find_core_extension_sync(core: &[u8], frame_size: usize, extension_type: u8) -> Option<usize> {
    let sync = match extension_type {
        0 => CORE_SYNC_XCH,
        2 => CORE_SYNC_X96,
        6 => CORE_SYNC_XXCH,
        _ => return None,
    };
    let bounded_size = frame_size.min(core.len());
    let mut word_offset = bounded_size / 4;
    let first_word = CORE_HEADER_BYTES.div_ceil(4);
    while word_offset > first_word {
        word_offset -= 1;
        let offset = word_offset.checked_mul(4)?;
        let word = core.get(offset..offset.checked_add(4)?)?;
        if u32::from_be_bytes(word.try_into().ok()?) == sync {
            return Some(offset);
        }
    }
    None
}

fn read_bits_at(bytes: &[u8], start: usize, width: usize) -> Option<u8> {
    let mut value = 0_u8;
    for offset in start..start.checked_add(width)? {
        let byte = bytes.get(offset / 8).copied()?;
        value = (value << 1) | ((byte >> (7 - offset % 8)) & 1);
    }
    Some(value)
}

#[cfg(test)]
mod tests {
    /// `DCA_EXSS_LBR`: only an EXSS-only frame is DTS Express, so after a core it changes nothing (tested below).
    const EXSS_LBR: u16 = 0x100;

    use super::*;
    use crate::dts_exss::{AssetSize, ComponentRange};

    const DTS_MKV: &[u8] = include_bytes!("../tests/fixtures/h264_dts.mkv");

    fn core_frame() -> Vec<u8> {
        let sync = 0x7ffe_8001_u32.to_be_bytes();
        let offset = DTS_MKV
            .windows(4)
            .position(|window| window == sync)
            .expect("fixture has a DTS core frame");
        let data = DTS_MKV.get(offset..).expect("core sync is inside fixture");
        let header = dts_header::parse(data).expect("fixture core header is valid");
        let frame_size = usize::try_from(header.frame_size).expect("frame size fits memory");
        data.get(..frame_size)
            .expect("fixture contains the complete core frame")
            .to_vec()
    }

    fn set_bits(data: &mut [u8], start: usize, width: usize, value: u8) {
        for offset in 0..width {
            let position = start + offset;
            let mask = 1_u8 << (7 - position % 8);
            if value & (1 << (width - offset - 1)) != 0 {
                if let Some(byte) = data.get_mut(position / 8) {
                    *byte |= mask;
                }
            } else if let Some(byte) = data.get_mut(position / 8) {
                *byte &= !mask;
            }
        }
    }

    fn exss(mask: u16) -> ExssHeader {
        ExssHeader {
            index: 0,
            header_size: 1,
            frame_size: 2,
            active_exss_masks: Vec::new(),
            assets: vec![AssetSize {
                offset: 1,
                size: 1,
                extension_mask: mask,
                components: vec![ComponentRange {
                    mask,
                    offset: 1,
                    size: 1,
                }],
            }],
        }
    }

    #[test]
    fn fixture_core_matches_ffprobe_profile_and_bit_rate() {
        let core = core_frame();
        assert_eq!(profile(&core, None), Some("DTS"));
        assert_eq!(reported_bit_rate(&core, None), Some(64_000));
    }

    #[test]
    fn core_header_extension_types_select_ffmpeg_profiles() {
        for (extension_type, expected) in [(0, "DTS-ES"), (2, "DTS 96/24"), (6, "DTS-ES")] {
            let mut core = core_frame();
            set_bits(&mut core, 80, 3, extension_type);
            set_bits(&mut core, 83, 1, 1);
            assert_eq!(profile(&core, None), Some(expected));
        }
    }

    #[test]
    fn exss_components_select_hd_profiles_and_zero_the_reported_bitrate() {
        let core = core_frame();
        for (mask, expected) in [
            // After a core, LBR keeps the core's profile (`dca_parse_params`; Express is the EXSS-only path).
            (EXSS_LBR, "DTS"),
            (EXSS_XLL, "DTS-HD MA"),
            (EXSS_XBR, "DTS-HD HRA"),
            (EXSS_XXCH, "DTS-HD HRA"),
            (EXSS_X96, "DTS-HD HRA"),
        ] {
            assert_eq!(profile(&core, Some(&exss(mask))), Some(expected));
            assert_eq!(reported_bit_rate(&core, Some(&exss(mask))), Some(0));
        }
        assert_eq!(profile(&core, Some(&exss(0x010))), Some("DTS"));
        assert_eq!(reported_bit_rate(&core, Some(&exss(0x010))), Some(0));
    }

    #[test]
    fn finds_core_extension_sync_words_from_the_end() {
        for (extension_type, sync) in [(0, CORE_SYNC_XCH), (2, CORE_SYNC_X96), (6, CORE_SYNC_XXCH)] {
            let mut frame = vec![0_u8; 32];
            let word = sync.to_be_bytes();
            frame.get_mut(24..28).expect("range is in frame").copy_from_slice(&word);
            assert_eq!(find_core_extension_sync(&frame, 32, extension_type), Some(24));
            assert_eq!(find_core_extension_sync(&frame, 20, extension_type), None);
        }
        assert_eq!(find_core_extension_sync(&[0; 8], 8, 1), None);
    }

    #[test]
    fn truncated_core_and_mutated_sync_are_rejected() {
        let core = core_frame();
        for length in 0..18 {
            assert_eq!(profile(core.get(..length).unwrap_or_default(), None), None);
        }
        let mut invalid = core;
        if let Some(first) = invalid.first_mut() {
            *first = 0;
        }
        assert_eq!(profile(&invalid, None), None);
    }

    proptest::proptest! {
        #[test]
        fn random_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..1024)) {
            let _ = profile(&bytes, None);
            let _ = reported_bit_rate(&bytes, None);
            let _ = find_core_extension_sync(&bytes, bytes.len(), 6);
        }
    }
}
