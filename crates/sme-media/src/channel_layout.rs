// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2006 Michael Niedermayer <michaelni@gmx.at>
// Copyright (c) 2008 Peter Ross
// Copyright (c) Stratos Contributors. Modified: ported native channel layout naming to Rust, 2026-10-26.
// Derived from: ffmpeg/libavutil/channel_layout.c @ 1041abdc962f
// Derived from: ffmpeg/libavutil/channel_layout.h @ 1041abdc962f

//! FFmpeg-compatible names and descriptions for native channel masks.

const CHANNEL_NAMES: &[(u8, &str)] = &[
    (0, "FL"),
    (1, "FR"),
    (2, "FC"),
    (3, "LFE"),
    (4, "BL"),
    (5, "BR"),
    (6, "FLC"),
    (7, "FRC"),
    (8, "BC"),
    (9, "SL"),
    (10, "SR"),
    (11, "TC"),
    (12, "TFL"),
    (13, "TFC"),
    (14, "TFR"),
    (15, "TBL"),
    (16, "TBC"),
    (17, "TBR"),
    (29, "DL"),
    (30, "DR"),
    (31, "WL"),
    (32, "WR"),
    (33, "SDL"),
    (34, "SDR"),
    (35, "LFE2"),
    (36, "TSL"),
    (37, "TSR"),
    (38, "BFC"),
    (39, "BFL"),
    (40, "BFR"),
    (41, "SSL"),
    (42, "SSR"),
    (43, "TTL"),
    (44, "TTR"),
    (61, "BIL"),
    (62, "BIR"),
];

// These masks and names follow channel_layout_map in FFmpeg 8.1.3.
const CHANNEL_LAYOUTS: &[(&str, u64)] = &[
    ("mono", 0x0000_0000_0000_0004),
    ("stereo", 0x0000_0000_0000_0003),
    ("2.1", 0x0000_0000_0000_000b),
    ("3.0", 0x0000_0000_0000_0007),
    ("3.0(back)", 0x0000_0000_0000_0103),
    ("4.0", 0x0000_0000_0000_0107),
    ("quad", 0x0000_0000_0000_0033),
    ("quad(side)", 0x0000_0000_0000_0603),
    ("3.1", 0x0000_0000_0000_000f),
    ("5.0", 0x0000_0000_0000_0037),
    ("5.0(side)", 0x0000_0000_0000_0607),
    ("4.1", 0x0000_0000_0000_010f),
    ("5.1", 0x0000_0000_0000_003f),
    ("5.1(side)", 0x0000_0000_0000_060f),
    ("6.0", 0x0000_0000_0000_0707),
    ("6.0(front)", 0x0000_0000_0000_06c3),
    ("3.1.2", 0x0000_0000_0000_500f),
    ("hexagonal", 0x0000_0000_0000_0137),
    ("6.1", 0x0000_0000_0000_070f),
    ("6.1(back)", 0x0000_0000_0000_013f),
    ("6.1(front)", 0x0000_0000_0000_06cb),
    ("7.0", 0x0000_0000_0000_0637),
    ("7.0(front)", 0x0000_0000_0000_06c7),
    ("7.1", 0x0000_0000_0000_063f),
    ("7.1(wide)", 0x0000_0000_0000_00ff),
    ("7.1(wide-side)", 0x0000_0000_0000_06cf),
    ("5.1.2", 0x0000_0000_0000_560f),
    ("5.1.2(back)", 0x0000_0000_0000_503f),
    ("octagonal", 0x0000_0000_0000_0737),
    ("cube", 0x0000_0000_0002_d033),
    ("5.1.4", 0x0000_0000_0002_d60f),
    ("7.1.2", 0x0000_0000_0000_563f),
    ("7.1.4", 0x0000_0000_0002_d63f),
    ("7.2.3", 0x0000_0008_0001_563f),
    ("9.1.4", 0x0000_0000_0002_d6ff),
    ("9.1.6", 0x0000_0030_0002_d6ff),
    ("hexadecagonal", 0x0000_0001_8003_f737),
    ("binaural", 0x6000_0000_0000_0000),
    ("downmix", 0x0000_0000_6000_0000),
    ("22.2", 0x0000_01f8_0003_ffff),
];

/// Return the conventional FFmpeg name for a complete native layout mask.
pub fn named(mask: u64) -> Option<&'static str> {
    CHANNEL_LAYOUTS
        .iter()
        .find_map(|(layout_name, layout_mask)| (*layout_mask == mask).then_some(*layout_name))
}

/// Describe a native channel mask as its named layout or as `N channels (FL+FR+...)`.
pub fn name(mask: u64) -> String {
    if let Some(layout_name) = named(mask) {
        return layout_name.to_owned();
    }

    // Without channels the source falls through to the unspecified-order form, without brackets.
    if mask == 0 {
        return "0 channels".to_owned();
    }
    let mut description = format!("{} channels (", mask.count_ones());
    let mut first = true;
    for index in 0_u8..64 {
        if mask & (1_u64 << index) == 0 {
            continue;
        }
        if !first {
            description.push('+');
        }
        first = false;
        if let Some((_, channel_name)) = CHANNEL_NAMES.iter().find(|(channel_index, _)| *channel_index == index) {
            description.push_str(channel_name);
        } else {
            description.push_str(&format!("USR{index}"));
        }
    }
    description.push(')');
    description
}

#[cfg(test)]
mod tests {
    use super::{CHANNEL_LAYOUTS, name, named};

    #[test]
    fn every_ffmpeg_channel_layout_map_entry_has_its_name() {
        for (expected_name, mask) in CHANNEL_LAYOUTS {
            assert_eq!(named(*mask), Some(*expected_name));
            assert_eq!(name(*mask), *expected_name);
        }
    }

    #[test]
    fn golden_audio_stream_layouts_match_native_masks() {
        // Unique native masks found in corpus/golden/fixtures-ffprobe/*.json:
        // mono 0x4; stereo 0x3; 5.1 0x3f; 5.1(side) 0x60f.
        // The two ambisonic 1 goldens use AV_CHANNEL_ORDER_AMBISONIC (not a native mask),
        // and the two `null` layouts carry no channel mask.
        for (mask, expected) in [(0x4, "mono"), (0x3, "stereo"), (0x3f, "5.1"), (0x60f, "5.1(side)")] {
            assert_eq!(name(mask), expected);
        }
    }

    #[test]
    fn descriptions_follow_native_channel_order_for_unknown_masks() {
        assert_eq!(name(0), "0 channels");
        // `7.1(wide)` is AV_CH_LAYOUT_7POINT1_WIDE_BACK (FLC/FRC beside 5.1 back), `7.1(wide-side)` the side form.
        assert_eq!(named(0xff), Some("7.1(wide)"));
        assert_eq!(named(0x6cf), Some("7.1(wide-side)"));
        assert_eq!(name(0x5), "2 channels (FL+FC)");
        assert_eq!(name(1_u64 << 20), "1 channels (USR20)");
    }

    #[test]
    fn existing_parser_layout_names_agree_for_the_masks_they_name() {
        use crate::ac3_header::Ac3Header;
        use crate::dts_header::DtsHeader;
        use crate::mlp_header::MlpHeader;
        use crate::riff::wave_format::WaveFormat;

        for (mask, expected) in [
            (0x4_u64, "mono"),
            (0x3, "stereo"),
            (0xb, "2.1"),
            (0x7, "3.0"),
            (0xf, "3.1"),
            (0x103, "3.0(back)"),
            (0x107, "4.0"),
            (0x10f, "4.1"),
            (0x603, "quad(side)"),
            (0x607, "5.0(side)"),
            (0x60f, "5.1(side)"),
        ] {
            let ac3 = Ac3Header {
                sync_word: 0,
                bitstream_id: 0,
                sample_rate: 0,
                frame_size: 0,
                bit_rate: 0,
                channel_mode: 0,
                lfe: false,
                channels: mask.count_ones(),
                channel_layout_mask: u32::try_from(mask).expect("predefined channel mask fits u32"),
                frame_type: None,
                substream_id: None,
                channel_map: None,
                num_blocks: 0,
            };
            assert_eq!(ac3.channel_layout(), Some(expected));
            assert_eq!(named(mask), ac3.channel_layout());
        }

        for (mask, expected) in [(0x4_u64, "mono"), (0x3, "stereo"), (0x3f, "5.1"), (0x60f, "5.1(side)")] {
            let channels = u16::try_from(mask.count_ones()).expect("small predefined channel count");
            let wave = WaveFormat {
                format_tag: 0,
                channels,
                sample_rate: 1,
                byte_rate: 0,
                block_align: 1,
                bits_per_sample: 0,
                extra_data: &[],
                valid_bits: None,
                channel_mask: Some(u32::try_from(mask).expect("predefined channel mask fits u32")),
                sub_format_guid: None,
                codec_name: None,
                codec_tag: String::new(),
            };
            assert_eq!(wave.channel_layout(), Some(expected));
            assert_eq!(named(mask), wave.channel_layout());
        }

        for (mask, audio_mode, lfe, expected) in [
            (0x4, 0, false, "mono"),
            (0x3, 2, false, "stereo"),
            (0x603, 8, false, "quad(side)"),
            (0x607, 9, false, "5.0(side)"),
            (0x60f, 9, true, "5.1(side)"),
        ] {
            let dts = DtsHeader {
                sample_rate: 0,
                channels: 0,
                bit_rate: None,
                frame_size: 0,
                bits_per_sample: 0,
                samples_per_frame: 0,
                audio_mode,
                lfe_present: lfe,
                extension_audio_present: false,
            };
            assert_eq!(dts.core_layout(), Some(expected));
            assert_eq!(named(mask), dts.core_layout());
        }

        for (mask, expected) in [
            (0x4_u64, "mono"),
            (0x3, "stereo"),
            (0x607, "5.0(side)"),
            (0x60f, "5.1(side)"),
        ] {
            let mlp = MlpHeader {
                sample_rate: 0,
                channels: u8::try_from(mask.count_ones()).expect("small predefined channel count"),
                channel_layout: mask,
                stream1_channels: 0,
                stream1_layout: 0,
                stream2_channels: 0,
                stream2_layout: 0,
                num_substreams: 0,
                header_size: 0,
            };
            assert_eq!(mlp.ffprobe_layout(), Some(expected));
            assert_eq!(named(mask), mlp.ffprobe_layout());
        }
    }
}
