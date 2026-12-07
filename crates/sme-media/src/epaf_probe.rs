// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2012 Paul B Mahol
// Copyright (c) Stratos Contributors. Modified: ported the Ensoniq Paris Audio File probe rules to Rust, 2026-11-03.
// Derived from: ffmpeg/libavformat/epafdec.c @ 1041abdc962f

//! The Ensoniq Paris Audio File (EPAF) probe: what `epaf_probe` and `epaf_read_header`
//! (`libavformat/epafdec.c`) make of a `.paf`, `.fap` or `.epaf` file with PCM.
//!
//! **Served:** an EPAF file ([`epaf_header::parse`]) with 8-bit or 16-bit PCM (`pcm_s8`, `pcm_s16le`, `pcm_s16be`),
//! any channel count (1 to 512), with audio data after the 2048-byte header. The stream is at the header's rate,
//! its bit rate is `rate * channels * bits`, and it has no channel layout (ffprobe leaves it unset). The duration is the
//! data bytes over the block align, rounded to the nearest whole frame (halves up), in ticks of `1/rate`.
//! **Falls back** ([`Error::Unsupported`] with the reason): no audio after the header, a duration under a microsecond,
//! codec 1 (24-bit Paris PCM, unsupported by the header reader), and every header the reader refuses.

use crate::codec::CodecId;
use crate::epaf_header;
use crate::malformed::{Error, Result};
use crate::probe::{
    Container, Disposition, FormatInfo, ProbeResult, Rational, StreamExtra, StreamInfo, StreamKind, TimeValue,
};
use crate::source::ByteSource;

fn unsupported<T>(reason: &'static str) -> Result<T> {
    Err(Error::Unsupported(reason))
}

/// The codec of an EPAF header name: codec, `sample_fmt`, bits of the codec.
fn codec_of(name: &str) -> Option<(CodecId, &'static str, u32)> {
    Some(match name {
        "pcm_s16le" => (CodecId::PcmS16le, "s16", 16),
        "pcm_s16be" => (CodecId::PcmS16be, "s16", 16),
        "pcm_s8" => (CodecId::PcmS8, "u8", 8),
        _ => return None,
    })
}

/// Probes an EPAF file with PCM.
///
/// # Errors
///
/// [`Error::Unsupported`] for every shape described in the module documentation; [`Error::Malformed`] for a header
/// [`epaf_header::parse`] refuses; [`Error::Io`] for a failing source.
pub fn probe(source: &mut dyn ByteSource) -> Result<ProbeResult> {
    let len = source.len();
    let max_header = usize::try_from(epaf_header::HEADER_LEN).unwrap_or(2048);
    let read = usize::try_from(len).map_or(max_header, |len| len.min(max_header));
    let mut head = vec![0u8; read];
    source.read_exact_at(0, &mut head)?;
    if epaf_header::probe_score(&head) == 0 {
        return unsupported("an EPAF header the reader's probe refuses");
    }
    let header = epaf_header::parse(&head)?;
    let Some((codec, sample_fmt, bits)) = codec_of(header.codec_name) else {
        return unsupported("an EPAF codec this probe does not serve");
    };
    if header.data_offset >= len {
        return unsupported("no EPAF data after the header");
    }
    let channels = u64::from(header.channels);
    let frame_bytes = u64::from(header.block_align);
    if channels == 0 || frame_bytes == 0 {
        return unsupported("an EPAF block align of zero");
    }
    let data_bytes = len.saturating_sub(header.data_offset);
    // ffprobe's duration: the data bytes over the block align, rounded to the nearest frame with halves going up
    // (measured: for 2-byte frames 1 byte gives 1, for 4-byte frames 1 byte gives 0 and 2 bytes gives 1).
    // Integer form: (2 * bytes + frame) / (2 * frame).
    let Some(ticks) = data_bytes
        .checked_mul(2)
        .and_then(|v| v.checked_add(frame_bytes))
        .and_then(|v| frame_bytes.checked_mul(2).map(|den| v / den))
    else {
        return unsupported("an EPAF duration that does not fit in checked arithmetic");
    };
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
    let Some(bit_rate) = u64::from(rate)
        .checked_mul(channels)
        .and_then(|v| v.checked_mul(u64::from(bits)))
    else {
        return unsupported("an EPAF bit rate that does not fit in checked arithmetic");
    };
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
        bits_per_raw_sample: None,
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
    let format = FormatInfo {
        container: Container::Epaf,
        // The format's duration is held in microseconds (`AV_TIME_BASE`), rounded from the stream's: 501/48000 s prints
        // as 0.010438 for the format and 0.010437 for the stream.
        duration: Some(TimeValue::new(duration_us, 1_000_000)),
        bit_rate: (format_bit_rate != 0).then_some(format_bit_rate),
        probe_score: Some(u32::from(epaf_header::PROBE_SCORE)),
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::SliceSource;

    fn make_epaf(tag: [u8; 4], le: bool, rate: u32, codec: u32, channels: u32, data_len: usize) -> Vec<u8> {
        let put = |v: u32| if le { v.to_le_bytes() } else { v.to_be_bytes() };
        let mut out = tag.to_vec();
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&u32::from(le).to_le_bytes());
        out.extend_from_slice(&put(rate));
        out.extend_from_slice(&put(codec));
        out.extend_from_slice(&put(channels));
        out.resize(epaf_header::HEADER_LEN as usize, 0);
        out.resize(out.len() + data_len, 0x42);
        out
    }

    #[test]
    fn little_endian_s16_mono() {
        let bytes = make_epaf(*b"fap ", true, 8000, 0, 1, 2000);
        let res = probe(&mut SliceSource::new(&bytes)).expect("probe");
        assert_eq!(res.format.container, Container::Epaf);
        assert_eq!(res.format.probe_score, Some(75));
        assert_eq!(res.streams.len(), 1);
        let s = &res.streams[0];
        assert_eq!(s.codec, CodecId::PcmS16le);
        assert_eq!(s.sample_rate, Some(8000));
        assert_eq!(s.channels, Some(1));
        assert_eq!(s.channel_layout, None);
        assert_eq!(s.duration.as_ref().map(|d| d.ticks), Some(1000));
    }

    #[test]
    fn big_endian_s16_stereo() {
        let bytes = make_epaf(*b" paf", false, 44100, 0, 2, 4000);
        let res = probe(&mut SliceSource::new(&bytes)).expect("probe");
        assert_eq!(res.format.container, Container::Epaf);
        let s = &res.streams[0];
        assert_eq!(s.codec, CodecId::PcmS16be);
        assert_eq!(s.sample_rate, Some(44100));
        assert_eq!(s.channels, Some(2));
        assert_eq!(s.duration.as_ref().map(|d| d.ticks), Some(1000));
    }

    #[test]
    fn pcm_s8_mono() {
        let bytes = make_epaf(*b"fap ", true, 22050, 2, 1, 1000);
        let res = probe(&mut SliceSource::new(&bytes)).expect("probe");
        let s = &res.streams[0];
        assert_eq!(s.codec, CodecId::PcmS8);
        assert_eq!(s.sample_rate, Some(22050));
        assert_eq!(s.channels, Some(1));
        assert_eq!(s.duration.as_ref().map(|d| d.ticks), Some(1000));
    }

    #[test]
    fn partial_frame_rounds_half_up() {
        // Mono 16-bit: frame_bytes = 2.
        // 1 byte remainder: (2 * 1 + 2) / 4 = 1 tick.
        let bytes = make_epaf(*b"fap ", true, 8000, 0, 1, 2001);
        let res = probe(&mut SliceSource::new(&bytes)).expect("probe");
        assert_eq!(res.streams[0].duration.as_ref().map(|d| d.ticks), Some(1001));

        // Stereo 16-bit: frame_bytes = 4.
        // 2 bytes remainder: (2 * 2 + 4) / 8 = 1 tick.
        let bytes = make_epaf(*b"fap ", true, 8000, 0, 2, 2002);
        let res = probe(&mut SliceSource::new(&bytes)).expect("probe");
        assert_eq!(res.streams[0].duration.as_ref().map(|d| d.ticks), Some(501));
    }

    #[test]
    fn no_data_after_header_is_unsupported() {
        let bytes = make_epaf(*b"fap ", true, 8000, 0, 1, 0);
        match probe(&mut SliceSource::new(&bytes)) {
            Err(Error::Unsupported(msg)) => assert!(msg.contains("no EPAF data"), "{msg}"),
            other => panic!("expected unsupported, got {other:?}"),
        }
    }

    #[test]
    fn bad_magic_is_unsupported() {
        let bytes = make_epaf(*b"xxxx", true, 8000, 0, 1, 1000);
        match probe(&mut SliceSource::new(&bytes)) {
            Err(Error::Unsupported(_)) => (),
            other => panic!("expected unsupported, got {other:?}"),
        }
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(data in proptest::collection::vec(proptest::num::u8::ANY, 0..3000)) {
            let _ = probe(&mut SliceSource::new(&data));
        }
    }
}
