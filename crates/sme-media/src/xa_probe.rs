// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2008 Robert Marston
// Copyright (c) Stratos Contributors. Modified: ported the Maxis XA probe rules to Rust, 2026-11-03.
// Derived from: ffmpeg/libavformat/xa.c @ 1041abdc962f

//! The Maxis XA probe: what `xa_probe` and `xa_read_header` make of an `.xa` file with EA Maxis ADPCM.
//!
//! **Served:** a Maxis XA file ([`xa_header::parse`]) with a channel count of 1 or 2, a sample rate of 1 to 192000 Hz,
//! bits per sample 4 to 32, and audio data after the 24-byte header. The stream has codec `adpcm_ea_maxis_xa`, `s16` format,
//! 0 bits per sample, no channel layout, and bit rate `15 * channels * 8 * rate / 28`. The duration is estimated from the
//! file data bytes over the bit rate using `av_rescale`, with format start time `0.000000` and stream start pts 0.
//! **Falls back** ([`Error::Unsupported`] with the reason): no audio after the header, channels outside 1 or 2, rate
//! above 192000, bits outside 4 to 32, a duration under a microsecond, and headers refused by the port.

use crate::codec::CodecId;
use crate::malformed::{Error, Result};
use crate::probe::{
    Container, Disposition, FormatInfo, ProbeResult, Rational, StreamExtra, StreamInfo, StreamKind, TimeValue,
};
use crate::source::ByteSource;
use crate::xa_header::{self, XaHeader};

/// The header size of an XA file.
const HEADER_LEN: usize = 24;

fn unsupported<T>(reason: &'static str) -> Result<T> {
    Err(Error::Unsupported(reason))
}

/// Probes a Maxis XA file.
///
/// # Errors
///
/// [`Error::Unsupported`] for shapes outside the served envelope; [`Error::Malformed`] for a header
/// [`xa_header::parse`] refuses; [`Error::Io`] for a failing source.
pub fn probe(source: &mut dyn ByteSource) -> Result<ProbeResult> {
    let len = source.len();
    if len < HEADER_LEN as u64 {
        return unsupported("file too short for an XA header");
    }
    let mut head = [0u8; HEADER_LEN];
    source.read_exact_at(0, &mut head)?;
    let header: XaHeader = xa_header::parse(&head)?;

    if header.channels == 0 || header.channels > 2 {
        return unsupported("an unsupported XA channel count");
    }
    if header.sample_rate == 0 || header.sample_rate > 192_000 {
        return unsupported("an unsupported XA sample rate");
    }
    if !(4..=32).contains(&header.bits_per_sample) {
        return unsupported("an unsupported XA bit count");
    }
    if len <= HEADER_LEN as u64 {
        return unsupported("no XA data after the header");
    }
    if header.bit_rate == 0 {
        return unsupported("an XA bit rate of zero");
    }

    let data_bytes = len - HEADER_LEN as u64;
    // FFmpeg demux.c: st->duration = av_rescale(filesize - 24, 8LL * st->time_base.den, bit_rate)
    // av_rescale(a, b, c) = (a * b + c / 2) / c
    let a = u128::from(data_bytes);
    let b = u128::from(header.sample_rate)
        .checked_mul(8)
        .ok_or(Error::Unsupported("sample rate overflow"))?;
    let c = u128::from(header.bit_rate);
    let scaled = a
        .checked_mul(b)
        .ok_or(Error::Unsupported("duration computation overflow"))?;
    let ticks = u64::try_from(
        scaled
            .checked_add(c / 2)
            .ok_or(Error::Unsupported("duration computation overflow"))?
            / c,
    )
    .map_err(|_| Error::Unsupported("a duration that does not fit"))?;

    let time_base = Rational {
        num: 1,
        den: u64::from(header.sample_rate),
    };
    let Some(duration_us) = TimeValue::new(ticks, header.sample_rate).in_units(1_000_000) else {
        return unsupported("a duration that does not fit");
    };
    if duration_us == 0 {
        return unsupported("a duration under a microsecond");
    }
    let format_bit_rate = (len as f64 * 8.0 * 1_000_000.0 / duration_us as f64) as u64;

    let codec = CodecId::AdpcmEaMaxisXa;
    let long_name = crate::codec_long_name::long_name(&codec).unwrap_or_default();
    let stream = StreamInfo {
        index: 0,
        kind: StreamKind::Audio,
        codec,
        profile: None,
        width: None,
        height: None,
        pix_fmt: None,
        sample_rate: Some(header.sample_rate),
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
        bit_rate: Some(u64::from(header.bit_rate)),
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
            sample_fmt: Some("s16"),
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
            container: Container::Xa,
            duration: Some(TimeValue::new(duration_us, 1_000_000)),
            bit_rate: Some(format_bit_rate),
            probe_score: Some(u32::from(xa_header::PROBE_EXTENSION)),
            start_time: Some(TimeValue::new(0, 1_000_000)),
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

    const MONO_22K: &[u8] = include_bytes!("../tests/fixtures/xa/xa_mono_22050_xa00.xa");
    const STEREO_44K: &[u8] = include_bytes!("../tests/fixtures/xa/xa_stereo_44100_xai0.xa");
    const STEREO_8K: &[u8] = include_bytes!("../tests/fixtures/xa/xa_stereo_8000_xaj0.xa");
    const MONO_11K: &[u8] = include_bytes!("../tests/fixtures/xa/xa_mono_11025_xa00_bits8.xa");

    fn probed(bytes: &[u8]) -> ProbeResult {
        probe(&mut SliceSource::new(bytes)).expect("a served file")
    }

    #[test]
    fn xa_fixtures_probe_successfully() {
        let m22 = probed(MONO_22K);
        assert_eq!(m22.format.container, Container::Xa);
        assert_eq!(m22.streams[0].codec, CodecId::AdpcmEaMaxisXa);
        assert_eq!(m22.streams[0].sample_rate, Some(22050));
        assert_eq!(m22.streams[0].channels, Some(1));
        assert_eq!(m22.streams[0].bit_rate, Some(94500));
        assert_eq!(m22.format.start_time, Some(TimeValue::new(0, 1_000_000)));

        let s44 = probed(STEREO_44K);
        assert_eq!(s44.streams[0].channels, Some(2));
        assert_eq!(s44.streams[0].sample_rate, Some(44100));

        let s8 = probed(STEREO_8K);
        assert_eq!(s8.streams[0].channels, Some(2));
        assert_eq!(s8.streams[0].sample_rate, Some(8000));

        let m11 = probed(MONO_11K);
        assert_eq!(m11.streams[0].channels, Some(1));
        assert_eq!(m11.streams[0].sample_rate, Some(11025));
    }

    #[test]
    fn xa_no_data_falls_back() {
        let no_data = &MONO_22K[..24];
        assert!(matches!(
            probe(&mut SliceSource::new(no_data)),
            Err(Error::Unsupported("no XA data after the header"))
        ));
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(data in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = probe(&mut SliceSource::new(&data));
        }
    }
}
