// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. Modified: ported the Konami PS2 SVAG probe rules to Rust, 2026-11-02.
// Derived from: ffmpeg/libavformat/svag.c @ 1041abdc962f

//! The Konami PS2 SVAG probe: what `svag_probe` and `svag_read_header` make of a `.svag` file with PSX ADPCM.
//!
//! **Served:** an SVAG file ([`svag_header::parse`]) with one or two channels, a positive sample rate and a data size that
//! gives at least one 16-byte block per channel. The codec is `adpcm_psx` (`s16p`, `bits_per_sample` 0, no `channel_layout`
//! printed for it, time base `1/rate`). The reader sets the stream's duration itself: the declared data size over 16 bytes
//! per channel (integer division), times 28 samples per block; the file size does not count. The stream prints no bit rate;
//! the format's is the file size over that duration. **Falls back** ([`Error::Unsupported`] with the reason): more than two
//! channels, a data size too small for one block, and a header the reader refuses.

use crate::codec::CodecId;
use crate::malformed::{Error, Result};
use crate::probe::{
    Container, Disposition, FormatInfo, ProbeResult, Rational, StreamExtra, StreamInfo, StreamKind, TimeValue,
};
use crate::source::ByteSource;
use crate::svag_header;

/// Bytes of one PSX ADPCM block per channel (`16 * nb_channels` in the reader's duration).
const BLOCK_BYTES: u64 = 16;
/// Samples per PSX ADPCM block (`* 28` in the reader's duration).
const SAMPLES_PER_BLOCK: u64 = 28;
/// The most channels served here: the mono and stereo layouts are the only ones measured.
const MAX_SERVED_CHANNELS: u32 = 2;
/// Bytes of the header the probe reads: the header fields are at most 20 bytes into the file.
const HEADER_READ: usize = 20;

fn unsupported<T>(reason: &'static str) -> Result<T> {
    Err(Error::Unsupported(reason))
}

/// Probes an SVAG file.
///
/// # Errors
///
/// [`Error::Unsupported`] for every shape described in the module documentation; [`Error::Malformed`] for a header
/// [`svag_header::parse`] refuses; [`Error::Io`] for a failing source.
pub fn probe(source: &mut dyn ByteSource) -> Result<ProbeResult> {
    let len = source.len();
    if len < HEADER_READ as u64 {
        return unsupported("a file too short for the SVAG header");
    }
    let mut head = [0u8; HEADER_READ];
    source.read_exact_at(0, &mut head)?;
    if svag_header::probe_score(&head) == 0 {
        return unsupported("an SVAG header the reader's probe refuses");
    }
    let header = svag_header::parse(&head)?;
    if header.channels > MAX_SERVED_CHANNELS {
        return unsupported("more than two SVAG channels");
    }
    // `st->duration = size / (16 * nb_channels) * 28` (svag.c:55): `size` is C `unsigned`, so the product wraps modulo 2^32
    // and is not a signed overflow. The divisor is at most 32 here, so the division cannot overflow.
    let blocks = header.size / (BLOCK_BYTES as u32 * header.channels);
    if blocks == 0 {
        return unsupported("an SVAG data size under one block per channel");
    }
    let ticks = u64::from(blocks.wrapping_mul(SAMPLES_PER_BLOCK as u32));
    let rate = header.sample_rate;
    let time_base = Rational {
        num: 1,
        den: u64::from(rate),
    };
    let Some(duration_us) = TimeValue::new(ticks, rate).in_units(1_000_000) else {
        return unsupported("a duration that does not fit");
    };
    if duration_us == 0 {
        return unsupported("a duration under a microsecond");
    }
    // `ic->bit_rate`: the file's bits over its duration, as a double truncated to an integer.
    let format_bit_rate = (len as f64 * 8.0 * 1_000_000.0 / duration_us as f64) as u64;
    let codec = CodecId::AdpcmPsx;
    let long_name = crate::codec_long_name::long_name(&codec).unwrap_or_default();
    let stream = StreamInfo {
        index: 0,
        kind: StreamKind::Audio,
        codec,
        profile: None,
        width: None,
        height: None,
        pix_fmt: None,
        sample_rate: Some(rate),
        channels: Some(header.channels),
        channel_layout: None,
        level: None,
        bits_per_raw_sample: None,
        nal_length_size: None,
        codec_tag: 0,
        r_frame_rate: Some(Rational { num: 0, den: 0 }),
        avg_frame_rate: Some(Rational { num: 0, den: 0 }),
        time_base,
        duration: Some(TimeValue { ticks, time_base }),
        language: None,
        disposition: Disposition::default(),
        bit_rate: None,
        nb_frames: None,
        tags: Vec::new(),
        tags_complete: true,
        side_data: Vec::new(),
        side_data_absent: true,
        ffprobe_extra: Some(StreamExtra {
            codec_long_name: long_name,
            mime_codec_string: String::new(),
            coded_size: None,
            has_b_frames: None,
            chroma_location: None,
            sample_fmt: Some("s16p"),
            bits_per_sample: 0,
            initial_padding: 0,
            id: None,
            start_pts: 0,
            duration_ts: Some(ticks),
            extradata_size: 0,
            audio_service_type: None,
        }),
        sample_aspect_ratio: None,
        display_aspect_ratio: None,
        field_order: None,
        color_range: None,
        color_space: None,
        color_transfer: None,
        color_primaries: None,
        video_signal_known: true,
        codec_private: Vec::new(),
    };
    Ok(ProbeResult {
        format: FormatInfo {
            container: Container::Svag,
            duration: Some(TimeValue::new(duration_us, 1_000_000)),
            bit_rate: Some(format_bit_rate),
            probe_score: Some(u32::from(svag_header::PROBE_SCORE)),
            start_time: None,
            tags: Vec::new(),
            tags_complete: true,
            attachments_complete: true,
        },
        streams: vec![stream],
        chapters: Vec::new(),
        chapters_complete: true,
        analysis_needed: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::SliceSource;

    const MONO: &[u8] = include_bytes!("../tests/fixtures/svag/mono_22050.svag");
    const STEREO: &[u8] = include_bytes!("../tests/fixtures/svag/stereo_22050.svag");

    fn probed(bytes: &[u8]) -> ProbeResult {
        probe(&mut SliceSource::new(bytes)).expect("a served file")
    }

    #[test]
    fn the_declared_size_gives_blocks_times_28_samples() {
        let result = probed(MONO);
        assert_eq!(result.format.container, Container::Svag);
        let stream = result.streams.first().expect("one stream");
        assert!(matches!(stream.codec, CodecId::AdpcmPsx));
        assert_eq!((stream.sample_rate, stream.channels), (Some(22050), Some(1)));
        // 4096 bytes / 16 = 256 blocks, times 28 samples.
        assert_eq!(stream.duration.as_ref().map(|d| d.ticks), Some(7168));
        assert_eq!(stream.bit_rate, None);
    }

    #[test]
    fn a_stereo_file_takes_16_bytes_per_channel_per_block() {
        let stream = probed(STEREO).streams.into_iter().next().expect("one stream");
        assert_eq!(stream.channels, Some(2));
        assert_eq!(stream.duration.as_ref().map(|d| d.ticks), Some(3584));
    }

    #[test]
    fn a_declared_size_whose_duration_wraps_at_32_bits_is_taken_modulo_2_to_the_32() {
        // size 0xFFFFFFF0, mono: 0x0FFFFFFF blocks times 28 is 7516192740, which the reference (32-bit unsigned) gives as 3221225444.
        let mut huge = MONO.to_vec();
        huge[4..8].copy_from_slice(&0xFFFF_FFF0u32.to_le_bytes());
        let stream = probed(&huge).streams.into_iter().next().expect("one stream");
        assert_eq!(stream.duration.as_ref().map(|d| d.ticks), Some(3_221_225_444));
    }

    #[test]
    fn more_than_two_channels_is_left_to_ffprobe() {
        let mut eight = MONO.to_vec();
        eight[12..16].copy_from_slice(&8u32.to_le_bytes());
        assert!(matches!(
            probe(&mut SliceSource::new(&eight)),
            Err(Error::Unsupported(text)) if text.contains("more than two")
        ));
    }

    #[test]
    fn a_data_size_under_one_block_is_left_to_ffprobe() {
        let mut small = MONO.to_vec();
        small[4..8].copy_from_slice(&15u32.to_le_bytes());
        assert!(matches!(
            probe(&mut SliceSource::new(&small)),
            Err(Error::Unsupported(text)) if text.contains("under one block")
        ));
    }

    #[test]
    fn every_prefix_of_a_served_file_is_handled_without_a_panic() {
        for cut in 0..MONO.len().min(64) {
            let _ = probe(&mut SliceSource::new(MONO.get(..cut).unwrap_or_default()));
        }
    }

    proptest::proptest! {
        #[test]
        fn random_bytes_after_the_header_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..300)) {
            let mut data = MONO[..20].to_vec();
            data.extend(bytes);
            let _ = probe(&mut SliceSource::new(&data));
        }
    }
}
