// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2012 Paul B Mahol
// Copyright (c) Stratos Contributors. Modified: ported the PVF probe rules to Rust, 2026-11-03.
// Derived from: ffmpeg/libavformat/pvfdec.c @ 1041abdc962f

//! The PVF probe: what `pvf_probe` and `pvf_read_header` make of a `PVF1\n` file with big-endian signed PCM.
//!
//! **Served:** a PVF file ([`pvf_header::parse`]) with a channel count, a sample rate and a sample size of 8, 16, 24 or
//! 32 bits, with audio after the header. The stream is at the header's rate, its bit rate is `rate * channels * bits`,
//! and it has no channel layout (ffprobe prints `unknown`). The duration is the data bytes over the block align, rounded
//! to the nearest whole frame with halves going up, in ticks of `1/rate` (the reference estimates the duration from the file
//! size and the bit rate, so every whole byte counts).
//! **Falls back** ([`Error::Unsupported`] with the reason): no audio after the header, a sample size that is not 8, 16, 24
//! or 32 bits, a sample rate of zero, and every other coding the header port refuses.

use crate::codec::CodecId;
use crate::malformed::{Error, Result};
use crate::probe::{
    Container, Disposition, FormatInfo, ProbeResult, Rational, StreamExtra, StreamInfo, StreamKind, TimeValue,
};
use crate::pvf_header::{self, PvfHeader};
use crate::source::ByteSource;

/// The header line's buffer check: maximum header bytes to scan.
const MAX_HEADER_SCAN: usize = 4096;

fn unsupported<T>(reason: &'static str) -> Result<T> {
    Err(Error::Unsupported(reason))
}

/// The codec of a PVF header name: codec, `sample_fmt`, bits of the codec.
fn codec_of(name: &str) -> Option<(CodecId, &'static str, u32)> {
    Some(match name {
        "pcm_s8" => (CodecId::PcmS8, "u8", 8),
        "pcm_s16be" => (CodecId::PcmS16be, "s16", 16),
        "pcm_s24be" => (CodecId::PcmS24be, "s32", 24),
        "pcm_s32be" => (CodecId::PcmS32be, "s32", 32),
        _ => return None,
    })
}

/// Probes a PVF file with PCM audio.
///
/// # Errors
///
/// [`Error::Unsupported`] for every shape described in the module documentation; [`Error::Malformed`] for a header
/// [`pvf_header::parse`] refuses; [`Error::Io`] for a failing source.
pub fn probe(source: &mut dyn ByteSource) -> Result<ProbeResult> {
    let len = source.len();
    let read = usize::try_from(len).map_or(MAX_HEADER_SCAN, |len| len.min(MAX_HEADER_SCAN));
    let mut head = vec![0u8; read];
    source.read_exact_at(0, &mut head)?;
    if !head.iter().skip(5).any(|&b| b == b'\n' || b == b'\r' || b == 0) && len > head.len() as u64 {
        return unsupported("PVF header line exceeds buffer");
    }
    let header: PvfHeader = pvf_header::parse(&head)?;
    let Some((codec, sample_fmt, bits)) = codec_of(header.codec_name) else {
        return unsupported("a PVF sample size without a served codec");
    };
    if header.bits_per_sample != bits {
        return unsupported("a PVF sample size that the codec does not take");
    }
    let rate = header.sample_rate;
    if rate == 0 {
        return unsupported("a PVF file without a sample rate");
    }
    if header.data_offset >= len {
        return unsupported("no PVF data after the header");
    }
    let channels = u64::from(header.channels);
    let frame_bytes = u64::from(header.block_align);
    if channels == 0 || frame_bytes == 0 {
        return unsupported("a PVF block align of zero");
    }
    let data_bytes = len - header.data_offset;
    // ffprobe's duration: the data bytes over the block align, rounded to the nearest frame with halves going up.
    // Integer form: (2 * bytes + frame) / (2 * frame).
    let ticks = (2 * data_bytes + frame_bytes) / (2 * frame_bytes);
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
    let bit_rate = u64::from(rate) * channels * u64::from(bits);
    // `ic->bit_rate`: the file's bits over its duration, as a double truncated to an integer.
    let format_bit_rate = (len as f64 * 8.0 * 1_000_000.0 / duration_us as f64) as u64;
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
        // ffprobe prints the raw depth for 24 and 32 bits only.
        bits_per_raw_sample: matches!(bits, 24 | 32).then_some(bits),
        nal_length_size: None,
        codec_tag: 0,
        r_frame_rate: Some(Rational { num: 0, den: 0 }),
        avg_frame_rate: Some(Rational { num: 0, den: 0 }),
        time_base,
        duration: Some(TimeValue { ticks, time_base }),
        language: None,
        disposition: Disposition::default(),
        bit_rate: Some(bit_rate),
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
            sample_fmt: Some(sample_fmt),
            bits_per_sample: bits,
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
            container: Container::Pvf,
            duration: Some(TimeValue::new(duration_us, 1_000_000)),
            bit_rate: Some(format_bit_rate),
            probe_score: Some(u32::from(pvf_header::PROBE_MAX)),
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

    const MONO_16: &[u8] = include_bytes!("../tests/fixtures/pvf/pvf_mono_8000_16.pvf");
    const STEREO_16: &[u8] = include_bytes!("../tests/fixtures/pvf/pvf_stereo_22050_16.pvf");
    const MONO_24: &[u8] = include_bytes!("../tests/fixtures/pvf/pvf_mono_44100_24.pvf");
    const MONO_8: &[u8] = include_bytes!("../tests/fixtures/pvf/pvf_mono_16000_8.pvf");

    fn probed(bytes: &[u8]) -> ProbeResult {
        probe(&mut SliceSource::new(bytes)).expect("a served file")
    }

    #[test]
    fn pvf_fixtures_probe_successfully() {
        let m16 = probed(MONO_16);
        assert_eq!(m16.format.container, Container::Pvf);
        assert_eq!(m16.streams[0].codec, CodecId::PcmS16be);
        assert_eq!(m16.streams[0].sample_rate, Some(8000));
        assert_eq!(m16.streams[0].channels, Some(1));
        assert_eq!(m16.streams[0].bits_per_raw_sample, None);

        let s16 = probed(STEREO_16);
        assert_eq!(s16.streams[0].codec, CodecId::PcmS16be);
        assert_eq!(s16.streams[0].channels, Some(2));

        let m24 = probed(MONO_24);
        assert_eq!(m24.streams[0].codec, CodecId::PcmS24be);
        assert_eq!(m24.streams[0].bits_per_raw_sample, Some(24));

        let m8 = probed(MONO_8);
        assert_eq!(m8.streams[0].codec, CodecId::PcmS8);
        assert_eq!(m8.streams[0].bits_per_raw_sample, None);
    }

    #[test]
    fn pvf_no_data_falls_back() {
        let no_data = b"PVF1\n1 8000 16\n".to_vec();
        assert!(matches!(
            probe(&mut SliceSource::new(&no_data)),
            Err(Error::Unsupported("no PVF data after the header"))
        ));
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(data in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = probe(&mut SliceSource::new(&data));
        }
    }
}
