// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The codec configuration records of video codecs (ISO/IEC 14496-15 and the AV1 and VP9 ISO-BMFF bindings): `avcC`,
//! `hvcC`, `av1C` and `vpcC`. The same bytes sit in an MP4 sample entry box and in a Matroska `CodecPrivate` (`avcC`,
//! `hvcC`, `av1C`), so one parser serves both containers. What they give is what `ffprobe` prints for the stream without
//! decoding it: `profile`, `level`, `pix_fmt`, and for H.264 `bits_per_raw_sample` and the length of the NAL length
//! prefix (`is_avc` and `nal_length_size`).
//!
//! A value the record does not hold is `None`, never a guess (a high-profile `avcC` without the chroma extension needs the
//! SPS; a `vpcC` has no level ffprobe agrees with). Every read is bounds-checked; a short or odd record gives fewer values,
//! not an error.

use crate::probe::Payload;

/// What a record says about the video stream.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct VideoConfig {
    /// ffprobe's `profile` (`High`, `Main 10`, `Constrained Baseline`).
    pub profile: Option<&'static str>,
    /// ffprobe's `level`: H.264 `level_idc`, HEVC `general_level_idc`, AV1 `seq_level_idx_0`.
    pub level: Option<i32>,
    /// The pixel format name (`yuv420p`, `yuv420p10le`).
    pub pix_fmt: Option<&'static str>,
    /// H.264's `bits_per_raw_sample` (the luma bit depth); ffprobe prints it for no other codec of the corpus.
    pub bits_per_raw_sample: Option<u32>,
    /// H.264 only: the size of the NAL length prefix (1 to 4); its presence means `is_avc` is true (length-prefixed units,
    /// not Annex B).
    pub nal_length_size: Option<u32>,
}

/// The pixel format name for a chroma format (0 gray, 1 4:2:0, 2 4:2:2, 3 4:4:4) and bit depth (8, 10, 12).
fn pix_fmt(chroma_format: u8, bit_depth: u8) -> Option<&'static str> {
    Some(match (chroma_format, bit_depth) {
        (0, 8) => "gray",
        (0, 10) => "gray10le",
        (0, 12) => "gray12le",
        (1, 8) => "yuv420p",
        (1, 10) => "yuv420p10le",
        (1, 12) => "yuv420p12le",
        (2, 8) => "yuv422p",
        (2, 10) => "yuv422p10le",
        (2, 12) => "yuv422p12le",
        (3, 8) => "yuv444p",
        (3, 10) => "yuv444p10le",
        (3, 12) => "yuv444p12le",
        _ => return None,
    })
}

/// `avcC`: profile from `profile_idc` and the constraint flags, level from `level_idc`, the NAL length from
/// `lengthSizeMinusOne`; chroma format and bit depth from the extension that high profiles carry after the parameter sets
/// (absent for a high profile: unknown; absent for every other profile: 8-bit 4:2:0).
pub fn parse_avc(data: &[u8]) -> Option<VideoConfig> {
    let (&version, rest) = data.split_first()?;
    let [profile_idc, compat, level, length_size, sps_count, ..] = *rest else {
        return Some(VideoConfig::default());
    };
    let profile = match (profile_idc, compat & 0x40 != 0, compat & 0x10 != 0) {
        (66, true, _) => "Constrained Baseline",
        (66, false, _) => "Baseline",
        (77, _, _) => "Main",
        (88, _, _) => "Extended",
        (100, _, _) => "High",
        (110, _, true) => "High 10 Intra",
        (110, _, false) => "High 10",
        (122, _, true) => "High 4:2:2 Intra",
        (122, _, false) => "High 4:2:2",
        (244, _, true) => "High 4:4:4 Intra",
        (244, _, false) => "High 4:4:4 Predictive",
        (44, _, _) => "CAVLC 4:4:4",
        (118, _, _) => "Multiview High",
        (128, _, _) => "Stereo High",
        _ => return Some(VideoConfig::default()),
    };
    let mut config = VideoConfig {
        profile: Some(profile),
        ..VideoConfig::default()
    };
    if version != 1 {
        return Some(config);
    }
    config.level = Some(i32::from(level));
    config.nal_length_size = Some(u32::from(length_size & 0x03) + 1);
    let high = matches!(profile_idc, 100 | 110 | 122 | 244 | 44 | 118 | 128);
    if !high {
        config.pix_fmt = Some("yuv420p");
        config.bits_per_raw_sample = Some(8);
        return Some(config);
    }
    // Skip the SPS list and the PPS list, then read the extension if it is there.
    let mut p = Payload::new(rest.get(5..)?);
    let skip_list = |count: u8, p: &mut Payload| -> Option<()> {
        for _ in 0..count {
            let len = usize::from(p.u16()?);
            p.skip(len)?;
        }
        Some(())
    };
    let parsed = skip_list(sps_count & 0x1F, &mut p)
        .and_then(|()| {
            let pps_count = p.u8()?;
            skip_list(pps_count, &mut p)
        })
        .and_then(|()| Some((p.u8()? & 0x03, (p.u8()? & 0x07) + 8, (p.u8()? & 0x07) + 8)));
    if let Some((chroma, luma, chroma_depth)) = parsed {
        if luma == chroma_depth {
            config.pix_fmt = pix_fmt(chroma, luma);
            config.bits_per_raw_sample = Some(u32::from(luma));
        }
    }
    Some(config)
}

/// `hvcC`: profile from `general_profile_idc`, level from `general_level_idc`, chroma format and luma bit depth from the
/// fixed fields.
pub fn parse_hevc(data: &[u8]) -> Option<VideoConfig> {
    let profile = match data.get(1)? & 0x1F {
        1 => Some("Main"),
        2 => Some("Main 10"),
        3 => Some("Main Still Picture"),
        4 => Some("Rext"),
        6 => Some("Multiview Main"),
        9 => Some("Scc"),
        _ => None,
    };
    let pix_fmt = match (data.get(16), data.get(17), data.get(18)) {
        (Some(chroma), Some(luma), Some(chroma_depth)) if luma & 7 == chroma_depth & 7 => {
            pix_fmt(chroma & 0x03, (luma & 0x07) + 8)
        }
        _ => None,
    };
    Some(VideoConfig {
        profile,
        level: data.get(12).map(|&l| i32::from(l)),
        pix_fmt,
        ..VideoConfig::default()
    })
}

/// `av1C`: profile, level, pixel format parsed through `av1_config::parse_av1_config_record`.
pub fn parse_av1(data: &[u8]) -> Option<VideoConfig> {
    let config = crate::av1_config::parse_av1_config_record(data).ok()?;
    // The decoder takes the format from the sequence header; an `av1C` that disagrees with it is not answered.
    let seq = config.sequence?;
    if (
        seq.bit_depth,
        seq.monochrome,
        seq.chroma_subsampling_x,
        seq.chroma_subsampling_y,
    ) != (
        config.bit_depth,
        config.monochrome,
        config.chroma_subsampling_x,
        config.chroma_subsampling_y,
    ) {
        return None;
    }
    let profile = match config.profile {
        0 => Some("Main"),
        1 => Some("High"),
        2 => Some("Professional"),
        _ => None,
    };
    let chroma = match (
        config.monochrome,
        config.chroma_subsampling_x,
        config.chroma_subsampling_y,
    ) {
        (true, _, _) => 0,
        (false, true, true) => 1,
        (false, true, false) => 2,
        (false, false, _) => 3,
    };
    Some(VideoConfig {
        profile,
        level: Some(i32::from(config.level)),
        pix_fmt: pix_fmt(chroma, config.bit_depth),
        ..VideoConfig::default()
    })
}

/// `vpcC`: profile, level (-99), pixel format parsed through `vpcc::parse_vpcc_record`.
pub fn parse_vp9(data: &[u8]) -> Option<VideoConfig> {
    let vpcc = crate::vpcc::parse_vpcc_record(data).ok()?;
    let profile = match vpcc.profile {
        0 => Some("Profile 0"),
        1 => Some("Profile 1"),
        2 => Some("Profile 2"),
        3 => Some("Profile 3"),
        _ => None,
    };
    let chroma = match vpcc.chroma_subsampling {
        0 | 1 => 1,
        2 => 2,
        3 => 3,
        _ => return None,
    };
    Some(VideoConfig {
        profile,
        level: Some(-99),
        pix_fmt: pix_fmt(chroma, vpcc.bit_depth),
        ..VideoConfig::default()
    })
}

/// The AAC profile name from the first 16 bits of an `AudioSpecificConfig` (5 bits of audio object type, 31 escaping to
/// 6 more): `LC`, `HE-AAC`, `HE-AACv2`, ... `None` for an object type ffprobe names no profile for.
pub fn aac_profile(first_16_bits: u16) -> Option<&'static str> {
    let mut object_type = u32::from(first_16_bits >> 11);
    if object_type == 31 {
        object_type = 32 + (u32::from(first_16_bits >> 5) & 0x3F);
    }
    match object_type {
        1 => Some("Main"),
        2 => Some("LC"),
        3 => Some("SSR"),
        4 => Some("LTP"),
        5 => Some("HE-AAC"),
        23 => Some("LD"),
        29 => Some("HE-AACv2"),
        39 => Some("ELD"),
        42 => Some("xHE-AAC"),
        _ => None,
    }
}

/// The record of a Matroska track: `CodecPrivate` of `V_MPEG4/ISO/AVC` is an `avcC`, of `V_MPEGH/ISO/HEVC` an `hvcC`, of
/// `V_AV1` an `av1C`, of `A_AAC` an `AudioSpecificConfig` (profile only); other codecs have no record to read (VP9's
/// profile is in the bitstream).
pub fn parse_matroska(codec: &crate::codec::CodecId, codec_private: &[u8]) -> Option<VideoConfig> {
    use crate::codec::CodecId;
    match codec {
        CodecId::H264 => parse_avc(codec_private),
        CodecId::Hevc => parse_hevc(codec_private),
        CodecId::Av1 => parse_av1(codec_private),
        // `CodecPrivate` of `A_AAC` is the AudioSpecificConfig.
        CodecId::Aac => codec_private.first_chunk::<2>().map(|&b| VideoConfig {
            profile: aac_profile(u16::from_be_bytes(b)),
            ..VideoConfig::default()
        }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(profile: &'static str, level: i32, pix_fmt: &'static str) -> VideoConfig {
        VideoConfig {
            profile: Some(profile),
            level: Some(level),
            pix_fmt: Some(pix_fmt),
            ..VideoConfig::default()
        }
    }

    #[test]
    fn avc_profiles_levels_pixel_formats_and_nal_length() {
        // High 10, one 2-byte SPS, one 1-byte PPS, then chroma 4:2:2 and 10-bit; level 3.0; 4-byte lengths.
        let high10 = [
            1,
            110,
            0,
            30,
            0xFF,
            0xE1,
            0,
            2,
            0x67,
            0x6E,
            1,
            0,
            1,
            0x68,
            0xFC | 2,
            0xF8 | 2,
            0xF8 | 2,
        ];
        assert_eq!(
            parse_avc(&high10),
            Some(VideoConfig {
                bits_per_raw_sample: Some(10),
                nal_length_size: Some(4),
                ..config("High 10", 30, "yuv422p10le")
            })
        );
        // Constrained baseline: no extension, 4:2:0, 8-bit, 2-byte lengths (lengthSizeMinusOne 1).
        assert_eq!(
            parse_avc(&[1, 66, 0x40, 12, 0xFD, 0xE0, 0]),
            Some(VideoConfig {
                bits_per_raw_sample: Some(8),
                nal_length_size: Some(2),
                ..config("Constrained Baseline", 12, "yuv420p")
            })
        );
        assert_eq!(
            parse_avc(&[1, 66, 0, 30, 0xFF, 0xE0, 0]).and_then(|c| c.profile),
            Some("Baseline")
        );
        // A high profile without the extension keeps what the record states and no pixel format.
        let no_extension = parse_avc(&[1, 100, 0, 30, 0xFF, 0xE0, 0, 0]).expect("record");
        assert_eq!(
            (no_extension.profile, no_extension.level, no_extension.pix_fmt),
            (Some("High"), Some(30), None)
        );
        assert_eq!(no_extension.bits_per_raw_sample, None);
        // Cut short, an unknown profile, nothing.
        assert_eq!(parse_avc(&[1, 100, 0]), Some(VideoConfig::default()));
        assert_eq!(parse_avc(&[1, 99, 0, 30, 0xFF, 0xE0, 0]), Some(VideoConfig::default()));
        assert_eq!(
            parse_avc(&[1, 100, 0, 30, 0xFF, 0xE1, 0xFF, 0xFF]).and_then(|c| c.pix_fmt),
            None
        );
        assert_eq!(parse_avc(&[]), None);
        // A version other than 1 gives the profile only.
        assert_eq!(
            parse_avc(&[2, 77, 0, 30, 0xFF, 0xE0, 0]).map(|c| (c.profile, c.level)),
            Some((Some("Main"), None))
        );
    }

    #[test]
    fn hevc_av1_and_vp9_records() {
        let mut hvcc = [0u8; 23];
        hvcc[1] = 2;
        hvcc[12] = 60;
        hvcc[16] = 0xFC | 1;
        hvcc[17] = 0xF8 | 2;
        hvcc[18] = 0xF8 | 2;
        assert_eq!(parse_hevc(&hvcc), Some(config("Main 10", 60, "yuv420p10le")));
        let short = parse_hevc(&hvcc[..10]).expect("record");
        assert_eq!(
            (short.profile, short.level, short.pix_fmt),
            (Some("Main 10"), None, None)
        );
        // `av1_main_8bit_420.mp4`'s record: the decoder's format follows its sequence header.
        let av1c = [
            0x81, 0x00, 0x0c, 0x00, 0x0a, 0x0b, 0x02, 0x00, 0x00, 0x05, 0x15, 0x7f, 0x8c, 0x02, 0xf8, 0x00, 0x40,
        ];
        assert_eq!(parse_av1(&av1c), Some(config("Main", 0, "yuv420p")));
        // Without a sequence header (or with one that disagrees) the format is not answered.
        assert_eq!(parse_av1(&[0x81, 0x08, 0x0C, 0]), None);
        let mut ten_bit = av1c;
        ten_bit[2] = 0x4c;
        assert_eq!(parse_av1(&ten_bit), None);
        assert_eq!(parse_av1(&[0x81]), None);
        let vpcc = parse_vp9(&[1, 0, 0, 0, 2, 10, (8 << 4) | (1 << 1), 0, 0, 0, 0, 0]).expect("record");
        assert_eq!(
            (vpcc.profile, vpcc.level, vpcc.pix_fmt),
            (Some("Profile 2"), Some(-99), Some("yuv420p"))
        );
        assert_eq!(parse_vp9(&[0, 0]), None);
    }

    #[test]
    fn matroska_records_by_codec() {
        use crate::codec::CodecId;
        assert_eq!(
            parse_matroska(
                &CodecId::Hevc,
                &[1, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 93, 0, 0, 0, 0xFD, 0xF8, 0xF8]
            )
            .map(|c| c.level),
            Some(Some(93))
        );
        assert_eq!(parse_matroska(&CodecId::Vp9, &[1, 2, 3]), None);
        assert_eq!(
            parse_matroska(&CodecId::Aac, &[0x12, 0x10]).and_then(|c| c.profile),
            Some("LC")
        );
        assert_eq!(
            parse_matroska(&CodecId::Aac, &[0x2B, 0x11]).and_then(|c| c.profile),
            Some("HE-AAC")
        );
        assert_eq!(parse_matroska(&CodecId::Aac, &[0x12]), None);
        assert_eq!(parse_matroska(&CodecId::Opus, &[1, 2, 3]), None);
    }

    #[test]
    fn hostile_records_never_panic() {
        for len in 0..40usize {
            for byte in [0u8, 0xFF, 0x7F, 1] {
                let data = vec![byte; len];
                std::hint::black_box((parse_avc(&data), parse_hevc(&data), parse_av1(&data), parse_vp9(&data)));
            }
        }
    }
}
