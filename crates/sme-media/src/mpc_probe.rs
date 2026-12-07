// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2006 Konstantin Shishkov
// Copyright (c) Stratos Contributors. Modified: ported the Musepack SV7 probe rules to Rust, 2026-11-03.
// Derived from: ffmpeg/libavformat/mpc.c @ 1041abdc962f

//! Probe implementation for Musepack SV7.
//!
//! Maps FFmpeg's `mpc_read_header` into `sme probe` through the header fields in [`crate::mpc_header`]: stereo at the rate
//! the extradata selects, the stream duration set to the declared frame count (`st->duration = fcount`, in 1152/rate
//! ticks), and no bit rate. The reader's packets carry no size the probe needs, so the frame data is not read.
//! Falls back to ffprobe for a zero or very large frame count (the reader's seek table is allocated per frame, and the
//! reference's allocation fails for counts near 2^28), and for a file with an APE or ID3v1 tag, which ffprobe reads.

use crate::codec::CodecId;
use crate::malformed::{Error, Result};
use crate::mpc_header;
use crate::probe::{
    Container, Disposition, FormatInfo, ProbeResult, Rational, StreamExtra, StreamInfo, StreamKind, TimeValue,
};
use crate::source::ByteSource;

/// The largest frame count served. The reference allocates a seek table of 16 bytes per frame; counts near 2^28 fail to
/// allocate there, so only counts far below that are answered here.
const MAX_FRAMES: u32 = 1 << 18;
/// The header bytes the reader needs: the magic, the frame count and the 16 bytes of extradata.
const HEADER_BYTES: usize = 24;
/// Where the 16 bytes of extradata start: after the magic, the version and the frame count.
const EXTRADATA_OFFSET: usize = 8;
/// The SV7 decoder's band limit (`BANDS` in `libavcodec/mpc.h`).
const DECODER_BANDS: u8 = 32;
/// The samples per Musepack frame (`MPC_FRAMESIZE`).
const FRAME_SIZE: u64 = 1152;
/// The size of an ID3v1 tag, which sits at the end of the file.
const ID3V1_BYTES: u64 = 128;
/// The size of an APE tag footer, which sits at the end of the file.
const APE_FOOTER_BYTES: u64 = 32;

fn gcd(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

/// Whether the file ends with an APE tag footer or an ID3v1 tag, which the reader reads for metadata.
fn has_end_tags(source: &mut dyn ByteSource, len: u64) -> Result<bool> {
    if len >= APE_FOOTER_BYTES {
        let mut footer = [0u8; 8];
        source.read_exact_at(len - APE_FOOTER_BYTES, &mut footer)?;
        if &footer == b"APETAGEX" {
            return Ok(true);
        }
    }
    if len >= ID3V1_BYTES {
        let mut id3 = [0u8; 3];
        source.read_exact_at(len - ID3V1_BYTES, &mut id3)?;
        if &id3 == b"TAG" {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Probe a Musepack SV7 file using its header fields.
pub fn probe(source: &mut dyn ByteSource) -> Result<ProbeResult> {
    let len = source.len();
    if len < HEADER_BYTES as u64 {
        return Err(Error::Unsupported("a Musepack file shorter than its header"));
    }
    let mut head = [0u8; HEADER_BYTES];
    source.read_exact_at(0, &mut head)?;
    let header = mpc_header::parse(&head).map_err(|_| Error::Unsupported("an unsupported Musepack header"))?;
    if header.version != 0x07 && header.version != 0x17 {
        return Err(Error::Unsupported("a Musepack version other than SV7"));
    }
    if header.frame_count == 0 || header.frame_count > MAX_FRAMES {
        return Err(Error::Unsupported("a Musepack frame count this probe does not serve"));
    }
    // The SV7 decoder the reference opens refuses 32 bands or more (`mpc7.c`: `maxbands >= BANDS`), and ffprobe then
    // fails. After the decoder's 32-bit byte swap of the extradata, the band count is the low six bits of its fourth byte.
    if head[EXTRADATA_OFFSET + 3] & 0x3F >= DECODER_BANDS {
        return Err(Error::Unsupported("a Musepack band count the SV7 decoder refuses"));
    }
    if has_end_tags(source, len)? {
        return Err(Error::Unsupported("a Musepack file with an APE or ID3v1 tag"));
    }

    let ticks = u64::from(header.frame_count);
    let sample_rate = u64::from(header.sample_rate);
    let divisor = gcd(FRAME_SIZE, sample_rate);
    let time_base = Rational {
        num: FRAME_SIZE / divisor,
        den: sample_rate / divisor,
    };
    let duration = TimeValue { ticks, time_base };
    let duration_us = duration
        .in_units(1_000_000)
        .ok_or(Error::Unsupported("Musepack duration does not fit in microseconds"))?;
    let format_bit_rate = (len as f64 * 8.0 * 1_000_000.0 / duration_us as f64) as u64;

    let stream = StreamInfo {
        index: 0,
        kind: StreamKind::Audio,
        codec: CodecId::Musepack7,
        profile: None,
        width: None,
        height: None,
        pix_fmt: None,
        sample_rate: Some(header.sample_rate),
        channels: Some(2),
        channel_layout: Some("stereo"),
        level: None,
        bits_per_raw_sample: None,
        nal_length_size: None,
        codec_tag: 0,
        r_frame_rate: Some(Rational { num: 0, den: 0 }),
        avg_frame_rate: Some(Rational { num: 0, den: 0 }),
        time_base,
        duration: Some(duration),
        language: None,
        disposition: Disposition::default(),
        bit_rate: None,
        nb_frames: None,
        tags: Vec::new(),
        tags_complete: true,
        side_data: Vec::new(),
        side_data_absent: true,
        ffprobe_extra: Some(StreamExtra {
            codec_long_name: "Musepack SV7",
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
            extradata_size: header.extradata.len(),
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

    let format = FormatInfo {
        container: Container::Mpc,
        duration: Some(TimeValue::new(duration_us, 1_000_000)),
        bit_rate: Some(format_bit_rate).filter(|&rate| rate > 0),
        probe_score: Some(100),
        start_time: Some(TimeValue::new(0, 1_000_000)),
        tags: Vec::new(),
        tags_complete: true,
        attachments_complete: true,
    };

    Ok(ProbeResult {
        format,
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

    const SV7_44100: &[u8] = include_bytes!("../tests/fixtures/mpc_probe/sv7_44100_100_frames.mpc");

    #[test]
    fn sv7_44100_matches_the_reference() {
        // ffprobe: time_base 32/1225, duration_ts=100 duration=2.612245, format bit_rate=14773, sample_fmt s16p
        let result = probe(&mut SliceSource::new(SV7_44100)).expect("probe");
        assert_eq!(result.format.container, Container::Mpc);
        assert_eq!(result.format.format_name(), "mpc");
        assert_eq!(result.format.bit_rate, Some(14_773));
        assert_eq!(
            result.format.duration.and_then(|d| d.ffprobe_seconds()),
            Some("2.612245".to_string())
        );
        let stream = &result.streams[0];
        assert_eq!(stream.codec, CodecId::Musepack7);
        assert_eq!(stream.time_base.to_string(), "32/1225");
        assert_eq!(stream.bit_rate, None);
        assert_eq!(stream.ffprobe_extra.as_ref().and_then(|e| e.sample_fmt), Some("s16p"));
    }

    #[test]
    fn zero_and_huge_frame_counts_are_left_to_ffprobe() {
        let mut zero = SV7_44100.to_vec();
        zero[4..8].copy_from_slice(&0u32.to_le_bytes());
        assert!(matches!(
            probe(&mut SliceSource::new(&zero)),
            Err(Error::Unsupported(_))
        ));
        let mut huge = SV7_44100.to_vec();
        huge[4..8].copy_from_slice(&(MAX_FRAMES + 1).to_le_bytes());
        assert!(matches!(
            probe(&mut SliceSource::new(&huge)),
            Err(Error::Unsupported(_))
        ));
    }

    #[test]
    fn a_cut_header_is_left_to_ffprobe() {
        assert!(matches!(
            probe(&mut SliceSource::new(&SV7_44100[..20])),
            Err(Error::Unsupported(_))
        ));
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = probe(&mut SliceSource::new(&bytes));
        }
    }
}
