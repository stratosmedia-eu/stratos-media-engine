// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2012 Andrew D'Addesio
// Copyright (c) 2013-2014 Mozilla Corporation
// copyright (c) 2005 Denes Balatoni ( dbalatoni programozo hu )
// Copyright (c) Stratos Contributors. Modified: ported OpusHead extradata parsing to Rust, 2026-10-24.
// Derived from: ffmpeg/libavcodec/opus/parse.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/opus/opus.h @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/vorbis_data.c @ 1041abdc962f
//! Parses OpusHead extradata and the channel metadata FFmpeg derives from it.

use crate::malformed::Malformed;

/// Maximum OpusHead channel count accepted by FFmpeg's family-2 mapping.
pub const MAX_OPUS_CHANNELS: usize = 227;
/// Sample format reported by ffprobe for Opus audio decoder.
pub const SAMPLE_FMT: &str = "fltp";
const OPUS_HEAD_SIZE: usize = 19;

fn file_offset(offset: usize) -> u64 {
    u64::try_from(offset).unwrap_or(u64::MAX)
}
const DEFAULT_MAP: [u8; 2] = [0, 1];
const DEFAULT_MONO: [u8; OPUS_HEAD_SIZE] = [
    b'O', b'p', b'u', b's', b'H', b'e', b'a', b'd', 1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0,
];
const DEFAULT_STEREO: [u8; OPUS_HEAD_SIZE] = [
    b'O', b'p', b'u', b's', b'H', b'e', b'a', b'd', 1, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0,
];

/// Parsed OpusHead fields. The channel map borrows the input or the static default map.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpusHead<'a> {
    /// OpusHead version (0 through 15).
    pub version: u8,
    /// Output channel count.
    pub channels: u8,
    /// Pre-skip in samples at 48 kHz.
    pub pre_skip: u16,
    /// Input sample rate in Hz; zero means unspecified.
    pub input_sample_rate: u32,
    /// Signed output gain in Q7.8 dB.
    pub output_gain: i16,
    /// Channel mapping family.
    pub mapping_family: u8,
    /// Number of Opus streams.
    pub stream_count: u8,
    /// Number of coupled (stereo) streams.
    pub coupled_count: u8,
    /// Per-output-channel map entries; 255 denotes silence.
    pub channel_map: &'a [u8],
    /// FFmpeg channel-layout speaker mask when represented as a native mask.
    pub channel_layout_mask: u64,
    /// FFprobe layout name when FFmpeg's layout is a named speaker layout.
    pub channel_layout: Option<&'static str>,
}

fn bytes<const N: usize>(data: &[u8], offset: usize) -> Result<[u8; N], Malformed> {
    let end = offset
        .checked_add(N)
        .ok_or(Malformed::new(file_offset(offset), "OpusHead offset overflow"))?;
    data.get(offset..end)
        .and_then(|slice| slice.try_into().ok())
        .ok_or(Malformed::new(file_offset(data.len()), "truncated OpusHead"))
}

fn family_one_layout(channels: u8) -> (u64, Option<&'static str>) {
    // ff_vorbis_ch_layouts[channels - 1], from vorbis_data.c and channel_layout.c.
    match channels {
        1 => (0x4, Some("mono")),
        2 => (0x3, Some("stereo")),
        3 => (0x7, Some("3.0")),
        4 => (0x33, Some("quad")),
        5 => (0x37, Some("5.0")),
        6 => (0x3f, Some("5.1")),
        // The seventh entry is 5.1 plus a back centre (vorbis_data.c), FFmpeg's "6.1", not 6.1(back).
        7 => (0x70f, Some("6.1")),
        8 => (0x63f, Some("7.1")),
        _ => (0, None),
    }
}

fn family_two_layout(channels: u8) -> Option<(u64, Option<&'static str>)> {
    let count = u16::from(channels);
    for order in 0..=15u16 {
        let square = (order + 1) * (order + 1);
        if count == square {
            let name = match order {
                0 => Some("ambisonic 0"),
                1 => Some("ambisonic 1"),
                2 => Some("ambisonic 2"),
                3 => Some("ambisonic 3"),
                4 => Some("ambisonic 4"),
                5 => Some("ambisonic 5"),
                6 => Some("ambisonic 6"),
                7 => Some("ambisonic 7"),
                8 => Some("ambisonic 8"),
                9 => Some("ambisonic 9"),
                10 => Some("ambisonic 10"),
                11 => Some("ambisonic 11"),
                12 => Some("ambisonic 12"),
                13 => Some("ambisonic 13"),
                14 => Some("ambisonic 14"),
                _ => None,
            };
            return Some((0, name));
        }
        if count == square + 2 {
            let name = match order {
                0 => Some("ambisonic 0+stereo"),
                1 => Some("ambisonic 1+stereo"),
                2 => Some("ambisonic 2+stereo"),
                3 => Some("ambisonic 3+stereo"),
                4 => Some("ambisonic 4+stereo"),
                5 => Some("ambisonic 5+stereo"),
                6 => Some("ambisonic 6+stereo"),
                7 => Some("ambisonic 7+stereo"),
                8 => Some("ambisonic 8+stereo"),
                9 => Some("ambisonic 9+stereo"),
                10 => Some("ambisonic 10+stereo"),
                11 => Some("ambisonic 11+stereo"),
                12 => Some("ambisonic 12+stereo"),
                13 => Some("ambisonic 13+stereo"),
                14 => Some("ambisonic 14+stereo"),
                _ => None,
            };
            return Some((0x3, name));
        }
    }
    None
}

/// Parses OpusHead extradata. If it is absent, `context_channels` supplies FFmpeg's default layout input.
///
/// With no extradata FFmpeg rejects more than two context channels; one context channel selects mono and all other
/// accepted values select stereo. The default header's sample rate, pre-skip and gain are zero.
pub fn parse<'a>(extradata: Option<&'a [u8]>, context_channels: u8) -> Result<OpusHead<'a>, Malformed> {
    let data = match extradata {
        Some(data) => data,
        None => {
            if context_channels > 2 {
                return Err(Malformed::new(0, "multichannel Opus requires extradata"));
            }
            if context_channels == 1 {
                &DEFAULT_MONO
            } else {
                &DEFAULT_STEREO
            }
        }
    };

    if data.len() < OPUS_HEAD_SIZE {
        return Err(Malformed::new(
            file_offset(data.len()),
            "OpusHead shorter than 19 bytes",
        ));
    }
    let version = *data.get(8).ok_or(Malformed::new(8, "truncated OpusHead version"))?;
    if version > 15 {
        return Err(Malformed::new(8, "unsupported OpusHead version"));
    }
    let channels = if extradata.is_some() {
        *data.get(9).ok_or(Malformed::new(9, "truncated OpusHead channels"))?
    } else if context_channels == 1 {
        1
    } else {
        2
    };
    if channels == 0 {
        return Err(Malformed::new(9, "zero OpusHead channels"));
    }
    let pre_skip = u16::from_le_bytes(bytes::<2>(data, 10)?);
    let input_sample_rate = u32::from_le_bytes(bytes::<4>(data, 12)?);
    let output_gain = i16::from_le_bytes(bytes::<2>(data, 16)?);
    let mapping_family = *data.get(18).ok_or(Malformed::new(18, "truncated mapping family"))?;

    let (stream_count, coupled_count, channel_map, channel_layout_mask, channel_layout) = match mapping_family {
        0 => {
            if channels > 2 {
                return Err(Malformed::new(9, "mapping family 0 supports at most two channels"));
            }
            let map = DEFAULT_MAP
                .get(..usize::from(channels))
                .ok_or(Malformed::new(9, "invalid default channel map"))?;
            let (mask, name) = if channels == 1 {
                (0x4, Some("mono"))
            } else {
                (0x3, Some("stereo"))
            };
            (1, channels.saturating_sub(1), map, mask, name)
        }
        1 | 2 | 255 => {
            let map_end = OPUS_HEAD_SIZE
                .checked_add(2)
                .and_then(|offset| offset.checked_add(usize::from(channels)))
                .ok_or(Malformed::new(19, "channel map size overflow"))?;
            if data.len() < map_end {
                return Err(Malformed::new(
                    file_offset(data.len()),
                    "truncated Opus channel mapping",
                ));
            }
            let stream_count = *data.get(19).ok_or(Malformed::new(19, "missing stream count"))?;
            let coupled_count = *data.get(20).ok_or(Malformed::new(20, "missing coupled stream count"))?;
            if stream_count == 0
                || coupled_count > stream_count
                || u16::from(stream_count) + u16::from(coupled_count) > u16::from(u8::MAX)
            {
                return Err(Malformed::new(19, "invalid Opus stream counts"));
            }
            let (mask, name) = match mapping_family {
                1 => {
                    if channels > 8 {
                        return Err(Malformed::new(9, "mapping family 1 supports at most eight channels"));
                    }
                    family_one_layout(channels)
                }
                2 => {
                    if usize::from(channels) > MAX_OPUS_CHANNELS {
                        return Err(Malformed::new(9, "too many family 2 channels"));
                    }
                    family_two_layout(channels).ok_or(Malformed::new(9, "invalid family 2 channel count"))?
                }
                _ => (0, None),
            };
            let map = data
                .get(OPUS_HEAD_SIZE + 2..map_end)
                .ok_or(Malformed::new(21, "truncated Opus channel map"))?;
            let coded_channels = u16::from(stream_count) + u16::from(coupled_count);
            for (index, &entry) in map.iter().enumerate() {
                if entry != u8::MAX && u16::from(entry) >= coded_channels {
                    let offset = 21usize
                        .checked_add(index)
                        .ok_or(Malformed::new(21, "channel map offset overflow"))?;
                    return Err(Malformed::new(file_offset(offset), "invalid Opus channel map entry"));
                }
            }
            (stream_count, coupled_count, map, mask, name)
        }
        _ => return Err(Malformed::new(18, "unsupported Opus mapping family")),
    };

    Ok(OpusHead {
        version,
        channels,
        pre_skip,
        input_sample_rate,
        output_gain,
        mapping_family,
        stream_count,
        coupled_count,
        channel_map,
        channel_layout_mask,
        channel_layout,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn truncated_headers_report_the_first_missing_byte() {
        for length in 0..OPUS_HEAD_SIZE {
            let error =
                parse(Some(DEFAULT_MONO.get(..length).expect("valid prefix")), 0).expect_err("truncated header");
            assert_eq!(error.offset, file_offset(length), "input length {length}");
        }

        let mut mapped = DEFAULT_STEREO.to_vec();
        if let Some(family) = mapped.get_mut(18) {
            *family = 1;
        }
        mapped.extend_from_slice(&[1, 1, 0, 1]);
        let truncated = mapped.get(..22).expect("valid prefix");
        let error = parse(Some(truncated), 0).expect_err("truncated channel mapping");
        assert_eq!(error.offset, 22);
    }

    #[test]
    fn absent_extradata_matches_ffmpeg_defaults() {
        let mono = parse(None, 1).expect("mono default");
        assert_eq!(
            (mono.channels, mono.pre_skip, mono.input_sample_rate, mono.output_gain),
            (1, 0, 0, 0)
        );
        assert_eq!(
            (mono.stream_count, mono.coupled_count, mono.channel_map),
            (1, 0, &[0][..])
        );
        assert_eq!((mono.channel_layout_mask, mono.channel_layout), (4, Some("mono")));
        let stereo = parse(None, 0).expect("stereo default");
        assert_eq!((stereo.channels, stereo.channel_map), (2, &[0, 1][..]));
        assert_eq!(stereo.channel_layout, Some("stereo"));
        assert!(parse(None, 3).is_err());
    }

    proptest! {
        #[test]
        fn random_bytes_never_panic(input in proptest::collection::vec(any::<u8>(), 0..512)) {
            let _ = parse(Some(&input), 0);
        }
    }
}
