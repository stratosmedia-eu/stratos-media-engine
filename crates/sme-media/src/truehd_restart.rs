// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2007-2008 Ian Caulfield
// Copyright (c) Stratos Contributors. Modified: ported TrueHD decoder restart-header selection, 2026-10-26.
// Derived from: ffmpeg/libavcodec/mlpdec.c @ 1041abdc962f

//! Selects FFmpeg's default TrueHD presentation and parses its restart-header channel assignments.

use crate::malformed::Malformed;
use crate::mlp_header::MlpHeader;

const RESTART_SYNC: u32 = 0x31ea >> 1;
/// FFmpeg's TrueHD decoder supports at most eight coded channels.
const MAX_CHANNELS: u8 = 8;
/// FFmpeg's TrueHD decoder accepts matrix channel indexes through seven.
const MAX_MATRIX_CHANNEL: u8 = 7;
/// `MAX_MATRIX_CHANNEL_MLP`: above it the decoder needs the TrueHD noise type (`0x31eb`), else it refuses the stream.
const MAX_MATRIX_CHANNEL_MLP: u8 = 5;
/// FFmpeg's channel lookup order in `thd_channel_layout_extract_channel`.
const THD_CHANNEL_ORDER: [u8; 20] = [0, 1, 2, 3, 9, 10, 12, 14, 6, 7, 4, 5, 8, 11, 33, 34, 31, 32, 13, 35];

/// The presentation FFmpeg's TrueHD decoder selects when no downmix is requested.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DefaultPresentation {
    /// Selected substream index after the decoder's three-substream cap.
    pub substream_index: u8,
    /// Native channel mask installed by FFmpeg for this substream.
    pub channel_mask: u64,
}

/// Restart-header channel bounds, matrix size, output assignments, and selected mask.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestartHeader {
    /// Default presentation selected from the major-sync header.
    pub presentation: DefaultPresentation,
    /// First coded channel in this substream.
    pub min_channel: u8,
    /// Last coded channel in this substream.
    pub max_channel: u8,
    /// Last channel entering the matrix stage.
    pub max_matrix_channel: u8,
    /// Matrix input channel to native output channel assignments.
    pub channel_assignments: Vec<u8>,
}

struct Bits<'a> {
    bytes: &'a [u8],
    position: usize,
}

impl Bits<'_> {
    fn read(&mut self, width: usize) -> Result<u32, Malformed> {
        let offset = u64::try_from(self.position / 8).unwrap_or(u64::MAX);
        let end = self
            .position
            .checked_add(width)
            .ok_or(Malformed::new(offset, "TrueHD bit offset overflow"))?;
        let total = self
            .bytes
            .len()
            .checked_mul(8)
            .ok_or(Malformed::new(offset, "TrueHD input size overflow"))?;
        if end > total {
            return Err(Malformed::new(offset, "truncated TrueHD restart header"));
        }
        let mut value = 0_u32;
        for bit in self.position..end {
            let byte = self
                .bytes
                .get(bit / 8)
                .copied()
                .ok_or(Malformed::new(offset, "truncated TrueHD restart header"))?;
            value = (value << 1) | u32::from((byte >> (7 - bit % 8)) & 1);
        }
        self.position = end;
        Ok(value)
    }

    fn skip(&mut self, width: usize) -> Result<(), Malformed> {
        let _ = self.read(width)?;
        Ok(())
    }
}

fn thd_channel_at(mask: u64, index: u8) -> Option<u8> {
    let mut found = 0_u8;
    for channel in THD_CHANNEL_ORDER {
        if mask & (1_u64 << channel) != 0 {
            if found == index {
                return Some(channel);
            }
            found = found.checked_add(1)?;
        }
    }
    None
}

fn native_channel_index(mask: u64, channel: u8) -> Option<u8> {
    let mut output_index = 0_u8;
    for bit in 0_u8..64 {
        if mask & (1_u64 << bit) != 0 {
            if bit == channel {
                return Some(output_index);
            }
            output_index = output_index.checked_add(1)?;
        }
    }
    None
}

/// Apply `read_major_sync`'s default TrueHD substream selection without a requested downmix.
pub fn default_presentation(header: &MlpHeader) -> Result<DefaultPresentation, Malformed> {
    let substreams = header.num_substreams;
    if substreams == 0 {
        return Err(Malformed::new(0, "TrueHD major sync has no substreams"));
    }
    let substream_index = substreams.saturating_sub(1).min(2);
    // `read_major_sync`'s substream masks, taken for `max_decoded_substream`: substream 0 is mono or stereo only, 1 is
    // stream 1's (six-channel) presentation, 2 is stream 2's (eight-channel) one or stream 1's when it states none.
    let channel_mask = match substream_index {
        0 if substreams == 1 && header.stream1_channels == 1 && header.stream2_channels == 1 => 1_u64 << 2,
        0 if header.stream1_channels == 2 && header.stream2_channels == 2 => 0x3,
        0 => 0,
        1 => header.stream1_layout,
        _ if header.stream2_layout != 0 => header.stream2_layout,
        _ => header.stream1_layout,
    };
    if channel_mask == 0 {
        return Err(Malformed::new(0, "TrueHD default presentation has no channel layout"));
    }
    Ok(DefaultPresentation {
        substream_index,
        channel_mask,
    })
}

/// Parse one TrueHD restart header using the major-sync header's selected default presentation.
pub fn parse(restart_header: &[u8], major_sync: &MlpHeader) -> Result<RestartHeader, Malformed> {
    let presentation = default_presentation(major_sync)?;
    let mut bits = Bits {
        bytes: restart_header,
        position: 0,
    };
    if bits.read(13)? != RESTART_SYNC {
        return Err(Malformed::new(0, "invalid TrueHD restart sync"));
    }
    let noise_type = bits.read(1)? != 0;
    bits.skip(16)?; // Output timestamp
    let min_channel = u8::try_from(bits.read(4)?).map_err(|_| Malformed::new(4, "invalid TrueHD minimum channel"))?;
    let max_channel = u8::try_from(bits.read(4)?).map_err(|_| Malformed::new(4, "invalid TrueHD maximum channel"))?;
    let max_matrix_channel =
        u8::try_from(bits.read(4)?).map_err(|_| Malformed::new(5, "invalid TrueHD matrix channel"))?;
    if max_matrix_channel > MAX_MATRIX_CHANNEL {
        return Err(Malformed::new(5, "TrueHD matrix channel exceeds decoder limit"));
    }
    if max_matrix_channel > MAX_MATRIX_CHANNEL_MLP && !noise_type {
        return Err(Malformed::new(
            5,
            "TrueHD matrix channels above 6 without the TrueHD noise type",
        ));
    }
    if max_channel.checked_add(1).is_none_or(|count| count > MAX_CHANNELS) || max_channel + 1 < min_channel {
        return Err(Malformed::new(5, "invalid TrueHD coded channel range"));
    }

    bits.skip(4 + 23 + 19 + 1 + 8 + 16)?;
    let assignment_count = usize::from(max_matrix_channel) + 1;
    let mut channel_assignments = vec![0_u8; assignment_count];
    for input_index in 0..assignment_count {
        let source_index = u8::try_from(bits.read(6)?).map_err(|_| Malformed::new(13, "invalid TrueHD assignment"))?;
        let channel = thd_channel_at(presentation.channel_mask, source_index)
            .ok_or(Malformed::new(13, "TrueHD assignment references absent channel"))?;
        let output_index = native_channel_index(presentation.channel_mask, channel)
            .ok_or(Malformed::new(13, "TrueHD assignment has no native channel index"))?;
        if output_index > max_matrix_channel {
            return Err(Malformed::new(13, "TrueHD assignment exceeds matrix channel range"));
        }
        let matrix_index = u8::try_from(input_index).map_err(|_| Malformed::new(13, "invalid TrueHD matrix index"))?;
        let assignment = channel_assignments
            .get_mut(usize::from(output_index))
            .ok_or(Malformed::new(13, "TrueHD output index exceeds matrix channel range"))?;
        *assignment = matrix_index;
    }
    bits.skip(8)?; // Restart-header checksum is logged, not rejected, by FFmpeg's decoder.
    Ok(RestartHeader {
        presentation,
        min_channel,
        max_channel,
        max_matrix_channel,
        channel_assignments,
    })
}

#[cfg(test)]
mod tests {
    use super::{DefaultPresentation, MAX_MATRIX_CHANNEL, RESTART_SYNC, default_presentation, parse};
    use crate::mlp_header::MlpHeader;

    const TRUEHD_SYNC_WORD: u32 = 0xf872_6fba;

    const TRUEHD_MONO_MKV: &[u8] = include_bytes!("../tests/fixtures/h264_truehd.mkv");
    const TRUEHD_51_MKV: &[u8] = include_bytes!("../tests/fixtures/h264_truehd_51.mkv");

    struct Writer(Vec<bool>);

    impl Writer {
        fn put(&mut self, value: u32, width: usize) {
            for bit in (0..width).rev() {
                self.0.push(bit < 32 && (value >> bit) & 1 != 0);
            }
        }
        fn bytes(&self) -> Vec<u8> {
            let mut bytes = vec![0_u8; self.0.len().div_ceil(8)];
            for (index, bit) in self.0.iter().enumerate() {
                if *bit {
                    if let Some(byte) = bytes.get_mut(index / 8) {
                        *byte |= 1 << (7 - index % 8);
                    }
                }
            }
            bytes
        }
    }

    fn restart(max_channel: u8, matrix: u8, assignments: &[u8]) -> Vec<u8> {
        let mut bits = Writer(Vec::new());
        bits.put(RESTART_SYNC, 13);
        // TrueHD streams with more than six channels use the 0x31eb noise type.
        bits.put(u32::from(matrix > 5), 1);
        bits.put(0, 16);
        bits.put(0, 4);
        bits.put(u32::from(max_channel), 4);
        bits.put(u32::from(matrix), 4);
        bits.put(0, 4 + 23 + 19 + 1 + 8 + 16);
        for assignment in assignments {
            bits.put(u32::from(*assignment), 6);
        }
        bits.put(0, 8);
        bits.bytes()
    }

    fn major_sync(bytes: &[u8]) -> MlpHeader {
        let signature = TRUEHD_SYNC_WORD.to_be_bytes();
        let offset = bytes
            .windows(signature.len())
            .position(|window| window == signature)
            .expect("fixture major sync");
        crate::mlp_header::parse(bytes.get(offset..).expect("sync offset in fixture")).expect("valid major sync")
    }

    #[test]
    fn decoder_default_masks_match_truehd_fixture_golden_layouts() {
        let mono = default_presentation(&major_sync(TRUEHD_MONO_MKV)).expect("mono presentation");
        let surround = default_presentation(&major_sync(TRUEHD_51_MKV)).expect("5.1 presentation");
        assert_eq!(mono.channel_mask, 0x4);
        assert_eq!(surround.channel_mask, 0x60f);
    }

    #[test]
    fn decoder_takes_stream_1_presentation_with_two_substreams() {
        // `max_decoded_substream` is 1, whose mask is `channel_layout_thd_stream1` (mlpdec.c `read_major_sync`).
        let header = MlpHeader {
            sample_rate: 48_000,
            channels: 6,
            channel_layout: 0x60f,
            stream1_channels: 6,
            stream1_layout: 0x60f,
            stream2_channels: 2,
            stream2_layout: 0x3,
            num_substreams: 2,
            header_size: 28,
        };
        assert_eq!(
            default_presentation(&header),
            Ok(DefaultPresentation {
                substream_index: 1,
                channel_mask: 0x60f
            })
        );
        // One substream: only mono or stereo (both streams stating it); anything else has no mask in the decoder.
        let single = MlpHeader {
            num_substreams: 1,
            ..header
        };
        assert!(default_presentation(&single).is_err());
    }

    #[test]
    fn restart_header_reports_default_presentation_and_eight_channel_assignments() {
        // A 7.1 stream: substream 2 decodes stream 2's eight-channel presentation.
        let header = MlpHeader {
            sample_rate: 48_000,
            channels: 8,
            channel_layout: 0x63f,
            stream1_channels: 6,
            stream1_layout: 0x60f,
            stream2_channels: 8,
            stream2_layout: 0x63f,
            num_substreams: 3,
            header_size: 28,
        };
        let input = restart(MAX_MATRIX_CHANNEL, MAX_MATRIX_CHANNEL, &[0, 1, 2, 3, 4, 5, 6, 7]);
        let result = parse(&input, &header).expect("hand-built 7.1 restart header");
        assert_eq!(
            result.presentation,
            DefaultPresentation {
                substream_index: 2,
                channel_mask: 0x63f
            }
        );
        assert_eq!(result.max_matrix_channel, 7);
        assert_eq!(result.channel_assignments.len(), 8);
        assert_eq!(result.channel_assignments, [0, 1, 2, 3, 6, 7, 4, 5]);
        // The same header with the MLP noise type is refused, as FFmpeg's decoder refuses it.
        let mut mlp_noise = input.clone();
        if let Some(byte) = mlp_noise.get_mut(1) {
            *byte &= !0x04;
        }
        assert!(parse(&mlp_noise, &header).is_err());
    }

    #[test]
    fn truncated_and_mutated_restart_headers_are_rejected() {
        let header = MlpHeader {
            sample_rate: 48_000,
            channels: 2,
            channel_layout: 3,
            stream1_channels: 2,
            stream1_layout: 3,
            stream2_channels: 2,
            stream2_layout: 3,
            num_substreams: 1,
            header_size: 28,
        };
        let bytes = restart(1, 1, &[0, 1]);
        assert!(parse(&bytes, &header).is_ok());
        for length in 0..bytes.len() {
            assert!(parse(bytes.get(..length).unwrap_or_default(), &header).is_err());
        }
        let mut changed = bytes;
        if let Some(byte) = changed.get_mut(0) {
            *byte ^= 0x80;
        }
        assert!(parse(&changed, &header).is_err());
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_restart_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..128)) {
            let header = MlpHeader { sample_rate: 48_000, channels: 2, channel_layout: 3, stream1_channels: 2,
                stream1_layout: 3, stream2_channels: 0, stream2_layout: 0, num_substreams: 1, header_size: 28 };
            let _ = parse(&bytes, &header);
        }
    }
}
