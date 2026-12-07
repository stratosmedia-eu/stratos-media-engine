// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2007 Konstantin Shishkov
// Copyright (c) Stratos Contributors. Modified: ported the Musepack SV8 probe rules to Rust, 2026-11-03.
// Derived from: ffmpeg/libavformat/mpc8.c @ 1041abdc962f

//! Probe implementation for Musepack SV8.
//!
//! Maps FFmpeg's `mpc8_read_header` into `sme probe` through the stream header in [`crate::mpc8_header`]: one or two
//! channels at the rate the header selects, the frame size from the extradata, and the stream duration `samples / frame
//! size` (integer division, in frame ticks). The packets carry no timestamps, so the frame data is not read.
//! Falls back to ffprobe for a file with no decoded samples, for more than two channels, for an APE footer (which ffprobe
//! reads), and for a stream header the port refuses.

use crate::codec::CodecId;
use crate::malformed::{Error, Result};
use crate::mpc8_header;
use crate::probe::{
    Container, Disposition, FormatInfo, ProbeResult, Rational, StreamExtra, StreamInfo, StreamKind, TimeValue,
};
use crate::source::ByteSource;

/// The bytes of the reference's first probe (`PROBE_BUF_MIN` in `libavformat/internal.h`).
const FIRST_PROBE_BYTES: usize = 2048;
/// The SV8 decoder's band limit (`BANDS` in `libavcodec/mpc.h`).
const DECODER_BANDS: u8 = 32;
/// The largest header read: the `MPCK` magic, the chunks up to `SH`. A header that does not fit goes to ffprobe.
const MAX_HEADER_BYTES: u64 = 64 * 1024;
/// The size of an APE tag footer, which sits at the end of the file (`ff_ape_parse_tag` reads it there).
const APE_FOOTER_BYTES: u64 = 32;
/// The size of the codec extradata the reader keeps (`ff_get_extradata(s, ..., 2)`).
const EXTRADATA_BYTES: usize = 2;

fn gcd(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

/// Whether the file ends with an APE tag footer.
fn has_ape_footer(source: &mut dyn ByteSource, len: u64) -> Result<bool> {
    if len < APE_FOOTER_BYTES {
        return Ok(false);
    }
    let mut footer = [0u8; 8];
    source.read_exact_at(len - APE_FOOTER_BYTES, &mut footer)?;
    Ok(&footer == b"APETAGEX")
}

/// Probe a Musepack SV8 file using its stream header.
pub fn probe(source: &mut dyn ByteSource) -> Result<ProbeResult> {
    let len = source.len();
    let mut prefix = vec![0u8; usize::try_from(len.min(MAX_HEADER_BYTES)).unwrap_or(0)];
    source.read_exact_at(0, &mut prefix)?;
    let header =
        mpc8_header::parse(&prefix).map_err(|_| Error::Unsupported("an SV8 header this reader does not model"))?;
    // The reference probes the first 2048 bytes first and stops there with score 49 ("valid MPC but no header yet") when
    // the `SH` packet does not end inside them; only a stream header inside that first probe gets score 100.
    let first_probe = prefix.get(..FIRST_PROBE_BYTES).unwrap_or(&prefix);
    if !mpc8_header::probe(first_probe) {
        return Err(Error::Unsupported(
            "an SV8 stream header past the reference's first probe",
        ));
    }
    // The SV8 decoder refuses 32 bands (`mpc8.c` `mpc8_decode_init`: the low five bits of the first extradata byte plus
    // one, `maxbands >= BANDS`), and ffprobe then fails.
    if header.extradata[0] & 0x1F >= DECODER_BANDS - 1 {
        return Err(Error::Unsupported("an SV8 band count the decoder refuses"));
    }
    if header.duration_frames == 0 {
        return Err(Error::Unsupported("an SV8 file with no whole frame"));
    }
    if header.channels > 2 {
        return Err(Error::Unsupported("an SV8 stream with more than two channels"));
    }
    if has_ape_footer(source, len)? {
        return Err(Error::Unsupported("an SV8 file with an APE tag"));
    }

    let frame_size = u64::from(header.frame_size);
    let sample_rate = u64::from(header.sample_rate);
    let divisor = gcd(frame_size, sample_rate);
    let time_base = Rational {
        num: frame_size / divisor,
        den: sample_rate / divisor,
    };
    let ticks = header.duration_frames;
    let duration = TimeValue { ticks, time_base };
    let duration_us = duration
        .in_units(1_000_000)
        .ok_or(Error::Unsupported("SV8 duration does not fit in microseconds"))?;
    let format_bit_rate = (len as f64 * 8.0 * 1_000_000.0 / duration_us as f64) as u64;

    let stream = StreamInfo {
        index: 0,
        kind: StreamKind::Audio,
        codec: CodecId::Musepack8,
        profile: None,
        width: None,
        height: None,
        pix_fmt: None,
        sample_rate: Some(header.sample_rate),
        channels: Some(u32::from(header.channels)),
        channel_layout: Some(if header.channels == 1 { "mono" } else { "stereo" }),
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
            codec_long_name: "Musepack SV8",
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
            extradata_size: EXTRADATA_BYTES,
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
        container: Container::Mpc8,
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

    const SV8_44100_STEREO: &[u8] = include_bytes!("../tests/fixtures/mpc8_probe/sv8_44100_stereo.mpc");

    #[test]
    fn sv8_44100_stereo_matches_the_reference() {
        // ffprobe: time_base 32/1225, duration_ts=86 duration=2.246531, format bit_rate=3137, format mpc8
        let result = probe(&mut SliceSource::new(SV8_44100_STEREO)).expect("probe");
        assert_eq!(result.format.container, Container::Mpc8);
        assert_eq!(result.format.format_name(), "mpc8");
        assert_eq!(result.format.bit_rate, Some(3_137));
        assert_eq!(
            result.format.duration.and_then(|d| d.ffprobe_seconds()),
            Some("2.246531".to_string())
        );
        let stream = &result.streams[0];
        assert_eq!(stream.codec, CodecId::Musepack8);
        assert_eq!(stream.time_base.to_string(), "32/1225");
        assert_eq!(stream.channel_layout, Some("stereo"));
        assert_eq!(stream.ffprobe_extra.as_ref().and_then(|e| e.duration_ts), Some(86));
    }

    #[test]
    fn an_ape_footer_and_a_cut_header_are_left_to_ffprobe() {
        let mut tagged = SV8_44100_STEREO.to_vec();
        tagged.extend_from_slice(b"APETAGEX");
        tagged.extend_from_slice(&[0; 24]);
        assert!(matches!(
            probe(&mut SliceSource::new(&tagged)),
            Err(Error::Unsupported(_))
        ));
        assert!(matches!(
            probe(&mut SliceSource::new(&SV8_44100_STEREO[..12])),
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
