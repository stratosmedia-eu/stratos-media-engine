// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2011 Max Horn
// Copyright (c) Stratos Contributors. Modified: ported the xWMA probe rules to Rust, 2026-11-03.
// Derived from: ffmpeg/libavformat/xwma.c @ 1041abdc962f

//! Probe implementation for Microsoft xWMA.
//!
//! Maps FFmpeg's `xwma_read_header` into `sme probe` through the header port in [`crate::xwma_header`]: WMA version 2
//! and WMA Professional, with the duration the reader takes from the last `dpds` entry or else from the data size and the
//! bit rate. The reader's first packet has no timestamp, so ffprobe prints no start time.
//! Falls back to ffprobe for other codecs, for header fields the reader keeps as C `int` out of range, for a file whose
//! data is empty, and for any header the port refuses.

use crate::codec::CodecId;
use crate::malformed::{Error, Result};
use crate::probe::{
    Container, Disposition, FormatInfo, ProbeResult, Rational, StreamExtra, StreamInfo, StreamKind, TimeValue,
};
use crate::source::ByteSource;
use crate::xwma_header::{self, XwmaHeader};

/// The largest header read: an xWMA header with its `dpds` table and the data chunk head. A `dpds` table that does not fit
/// goes to ffprobe, which is the same answer as the port refusing a cut header.
const MAX_HEADER_BYTES: u64 = 64 * 1024;

/// Probe an xWMA file using its headers and stream facts.
pub fn probe(source: &mut dyn ByteSource) -> Result<ProbeResult> {
    let len = source.len();
    let mut prefix = vec![0u8; usize::try_from(len.min(MAX_HEADER_BYTES)).unwrap_or(0)];
    source.read_exact_at(0, &mut prefix)?;
    let header =
        xwma_header::parse(&prefix).map_err(|_| Error::Unsupported("an xWMA header this reader does not model"))?;
    served(&header)?;

    let format = &header.format;
    let sample_rate = format.sample_rate;
    let ticks = header
        .duration_samples
        .ok_or(Error::Unsupported("an xWMA file without a duration"))?;
    let time_base = Rational {
        num: 1,
        den: u64::from(sample_rate),
    };
    let duration_us = TimeValue::new(ticks, sample_rate)
        .in_units(1_000_000)
        .ok_or(Error::Unsupported("duration does not fit in microseconds"))?;
    let format_duration = (duration_us > 0).then(|| TimeValue::new(duration_us, 1_000_000));
    // ffprobe's format bit rate: the file size over the format duration.
    let format_bit_rate = (duration_us > 0)
        .then(|| (len as f64 * 8.0 * 1_000_000.0 / duration_us as f64) as u64)
        .filter(|&rate| rate > 0);

    let codec_long_name = match header.codec_name {
        Some("wmav2") => "Windows Media Audio 2",
        Some("wmapro") => "Windows Media Audio 9 Professional",
        _ => return Err(Error::Unsupported("an xWMA codec this reader does not model")),
    };
    let codec = match header.codec_name {
        Some("wmav2") => CodecId::WmaV2,
        _ => CodecId::WmaPro,
    };

    let stream = StreamInfo {
        index: 0,
        kind: StreamKind::Audio,
        codec,
        profile: None,
        width: None,
        height: None,
        pix_fmt: None,
        sample_rate: Some(sample_rate),
        channels: Some(u32::from(format.channels)),
        channel_layout: None,
        level: None,
        bits_per_raw_sample: None,
        nal_length_size: None,
        codec_tag: u32::from(format.format_tag),
        r_frame_rate: Some(Rational { num: 0, den: 0 }),
        avg_frame_rate: Some(Rational { num: 0, den: 0 }),
        time_base,
        duration: Some(TimeValue { ticks, time_base }),
        language: None,
        disposition: Disposition::default(),
        bit_rate: (header.bit_rate != 0).then_some(header.bit_rate),
        nb_frames: None,
        tags: Vec::new(),
        tags_complete: true,
        side_data: Vec::new(),
        side_data_absent: true,
        ffprobe_extra: Some(StreamExtra {
            codec_long_name,
            mime_codec_string: String::new(),
            coded_size: None,
            has_b_frames: None,
            chroma_location: None,
            sample_fmt: Some("fltp"),
            bits_per_sample: 0,
            initial_padding: 0,
            id: None,
            start_pts: 0,
            duration_ts: Some(ticks),
            extradata_size: header.extra_data.len(),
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
        container: Container::XWma,
        duration: format_duration,
        bit_rate: format_bit_rate,
        probe_score: Some(u32::from(xwma_header::PROBE_SCORE)),
        start_time: None,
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

/// WMA version 2 sample rates the reference decodes at 1 and 2 channels; other rates, and
/// the 2 and 7 Hz ones the reference accepts, go to ffprobe.
const WMAV2_RATES: [u32; 7] = [8000, 11025, 16000, 22050, 32000, 44100, 48000];
/// WMA Professional sample rates the reference accepts at 1, 2, 3, 6 and 8 channels.
const WMAPRO_RATES: [u32; 8] = [22050, 32000, 44100, 48000, 64000, 88200, 96000, 192000];

/// The files this probe answers: those the reference answers identically. Everything else is
/// left to ffprobe, which refuses some of these headers because the WMA decoder it opens rejects them.
fn served(header: &XwmaHeader<'_>) -> Result<()> {
    let format = &header.format;
    let accepted = match header.codec_name {
        Some("wmav2") => matches!(format.channels, 1 | 2) && WMAV2_RATES.contains(&format.sample_rate),
        Some("wmapro") => matches!(format.channels, 1 | 2 | 3 | 6 | 8) && WMAPRO_RATES.contains(&format.sample_rate),
        _ => false,
    };
    // Only 16-bit files are served (other bit counts open in the reference only for some byte rates); a byte rate of 0, a
    // bit rate (`byte_rate * 8`) that does not fit the C `int` the reader and the decoder keep it in, and codec extradata
    // in the file are refused by the decoder the reference opens.
    if !accepted
        || format.bits_per_sample != 16
        || format.block_align == 0
        || format.byte_rate == 0
        || u64::from(format.byte_rate) * 8 > u64::from(i32::MAX.unsigned_abs())
        || !format.extra_data.is_empty()
        || (header.codec_name == Some("wmav2")
            && !wmav2_bit_rate_opens(format.byte_rate, format.channels, format.sample_rate))
    {
        return Err(Error::Unsupported(
            "an xWMA header ffprobe may refuse (WMA decoder open)",
        ));
    }
    Ok(())
}

/// Bits per sample and channel up to which a WMA v2 file is served. The decoder refuses a file when `byte_offset_bits`
/// (from the bits per sample in float arithmetic, `wma.c` `ff_wma_init`) passes `MIN_CACHE_BITS`, which happens from about
/// 8192 bits per sample; real xWMA files stay below 10, so this bound keeps far from the edge instead of copying the float
/// rule.
const WMAV2_MAX_BITS_PER_SAMPLE: u64 = 256;

/// Whether the WMA v2 decoder the reference opens accepts the bit rate (see [`WMAV2_MAX_BITS_PER_SAMPLE`]).
fn wmav2_bit_rate_opens(byte_rate: u32, channels: u16, sample_rate: u32) -> bool {
    let samples_per_second = u64::from(channels) * u64::from(sample_rate);
    u64::from(byte_rate) * 8 <= WMAV2_MAX_BITS_PER_SAMPLE * samples_per_second
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::SliceSource;

    const WMAV2_STEREO: &[u8] = include_bytes!("../tests/fixtures/xwma/wmav2_stereo_44k.xwma");
    const WMAPRO_6CH: &[u8] = include_bytes!("../tests/fixtures/xwma/wmapro_6ch_dpds.xwma");
    const DATA_SIZE_ZERO: &[u8] = include_bytes!("../tests/fixtures/xwma/data_size_zero.xwma");

    /// An xWMA file with the given fmt fields, optional extradata, and a data chunk of `data_len` bytes.
    fn file(
        (tag, channels, rate, avg, align, bits): (u16, u16, u32, u32, u16, u16),
        extra: &[u8],
        data_len: u32,
    ) -> Vec<u8> {
        let mut fmt = Vec::new();
        fmt.extend_from_slice(&tag.to_le_bytes());
        fmt.extend_from_slice(&channels.to_le_bytes());
        fmt.extend_from_slice(&rate.to_le_bytes());
        fmt.extend_from_slice(&avg.to_le_bytes());
        fmt.extend_from_slice(&align.to_le_bytes());
        fmt.extend_from_slice(&bits.to_le_bytes());
        fmt.extend_from_slice(&(extra.len() as u16).to_le_bytes());
        fmt.extend_from_slice(extra);
        let mut body = b"XWMAfmt ".to_vec();
        body.extend_from_slice(&(fmt.len() as u32).to_le_bytes());
        body.extend_from_slice(&fmt);
        body.extend_from_slice(b"data");
        body.extend_from_slice(&data_len.to_le_bytes());
        body.extend(std::iter::repeat_n(0u8, data_len as usize));
        let mut out = b"RIFF".to_vec();
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(&body);
        out
    }

    fn probe_bytes(bytes: &[u8]) -> Result<ProbeResult> {
        probe(&mut SliceSource::new(bytes))
    }

    #[test]
    fn wmav2_stereo_matches_the_reference() {
        // ffprobe: codec_name=wmav2 sample_rate=44100 channels=2 duration_ts=12293 duration=0.278753 bit_rate=128000
        let result = probe_bytes(WMAV2_STEREO).expect("probe wmav2 fixture");
        assert_eq!(result.format.container, Container::XWma);
        assert_eq!(result.format.format_name(), "xwma");
        assert_eq!(
            result.format.duration.and_then(|d| d.ffprobe_seconds()),
            Some("0.278753".to_string())
        );
        assert_eq!(result.format.start_time, None);
        let stream = &result.streams[0];
        assert_eq!(stream.codec, CodecId::WmaV2);
        assert_eq!(stream.bit_rate, Some(128_000));
        let extra = stream.ffprobe_extra.as_ref().expect("extra");
        assert_eq!(extra.codec_long_name, "Windows Media Audio 2");
        assert_eq!(extra.extradata_size, 6);
        assert_eq!(extra.duration_ts, Some(12_293));
    }

    #[test]
    fn wmapro_six_channels_uses_the_dpds_duration() {
        // ffprobe: codec_name=wmapro channels=6 duration_ts=2500 duration=0.052083 bit_rate=192000
        let result = probe_bytes(WMAPRO_6CH).expect("probe wmapro fixture");
        assert_eq!(result.streams[0].codec, CodecId::WmaPro);
        assert_eq!(result.streams[0].channels, Some(6));
        assert_eq!(
            result.streams[0].duration.and_then(|d| d.ffprobe_seconds()),
            Some("0.052083".to_string())
        );
    }

    #[test]
    fn zero_data_size_has_no_format_duration() {
        // ffprobe: stream duration_ts=0 duration=0.000000, no format duration and no format bit rate.
        let result = probe_bytes(DATA_SIZE_ZERO).expect("probe zero-size fixture");
        assert_eq!(result.format.duration, None);
        assert_eq!(result.format.bit_rate, None);
        assert_eq!(
            result.streams[0].ffprobe_extra.as_ref().map(|e| e.duration_ts),
            Some(Some(0))
        );
    }

    #[test]
    fn codec_extradata_in_the_file_is_left_to_ffprobe() {
        let bytes = file((0x162, 6, 48000, 24000, 2230, 16), &[0; 18], 30000);
        assert!(matches!(probe_bytes(&bytes), Err(Error::Unsupported(_))));
    }

    #[test]
    fn sample_rates_the_reference_refuses_are_left_to_ffprobe() {
        for rate in [1, 2, 7, 0x7FFF_FFFF, 0x8000_0000] {
            let bytes = file((0x161, 2, rate, 16000, 2230, 16), &[], 4460);
            assert!(matches!(probe_bytes(&bytes), Err(Error::Unsupported(_))), "rate {rate}");
        }
    }

    #[test]
    fn zero_block_align_and_other_bit_counts_are_left_to_ffprobe() {
        assert!(matches!(
            probe_bytes(&file((0x161, 2, 44100, 16000, 0, 16), &[], 4460)),
            Err(Error::Unsupported(_))
        ));
        assert!(matches!(
            probe_bytes(&file((0x161, 2, 44100, 16000, 2230, 8), &[], 4460)),
            Err(Error::Unsupported(_))
        ));
    }

    #[test]
    fn a_cut_header_is_left_to_ffprobe() {
        assert!(matches!(probe_bytes(&WMAV2_STEREO[..40]), Err(Error::Unsupported(_))));
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = probe_bytes(&bytes);
        }
    }
}
