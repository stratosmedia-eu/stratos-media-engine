// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2001,2003 BERO
// Copyright (c) 2011 Justin Ruggles
// Copyright (c) Stratos Contributors. Modified: ported the CRI ADX probe to Rust, 2026-11-02.
// Derived from: ffmpeg/libavformat/adxdec.c @ 1041abdc962f

//! The CRI ADX probe: what `adx_probe` and `adx_read_header` make of an `.adx` file with ADPCM.
//!
//! **Served:** an ADX file ([`adx_header::parse`]) of one or two channels whose audio after the header is a whole number
//! of packets (18 bytes per channel each). The codec is `adpcm_adx`, `channel_layout` `mono` or `stereo`, and the stream
//! has 32 samples per packet: the duration is the packet count times 32 samples (the reader sets no duration; ffprobe
//! reads the packets). The stream's bit rate is the header port's `rate * channels * 18 * 8 / 32`.
//! **Falls back** ([`Error::Unsupported`] with the reason): a file whose audio is not a whole number of packets (cut or
//! extended), more than two channels, a header the reader refuses, and a file without an audio packet.

use crate::adx_header;
use crate::codec::CodecId;
use crate::malformed::{Error, Result};
use crate::probe::{
    AnalysisNeeded, Container, Disposition, FormatInfo, ProbeResult, Rational, StreamExtra, StreamInfo, StreamKind,
    TimeValue,
};
use crate::source::ByteSource;

/// The samples one packet holds (`BLOCK_SAMPLES` in `adxdec.c`), and the bytes one channel's packet takes
/// (`BLOCK_SIZE`).
const SAMPLES_PER_PACKET: u64 = 32;
const BLOCK_BYTES: u64 = 18;
/// The most channels served here; the reader takes more, but no stereo-or-mono layout names them.
const MAX_SERVED_CHANNELS: u32 = 2;
/// The magic and the header offset the probe reads before the header: `n` (the big-endian 16-bit word at byte 2).
const PREFIX_BYTES: usize = 4;
/// The copyright string the probe looks for at `n - 2` (`adx_probe`).
const COPYRIGHT: &[u8; 6] = b"(c)CRI";
/// The smallest offset `n` the probe accepts (`adx_probe`), the same bound `adx_header` applies.
const PROBE_MIN_OFFSET: u64 = 8;

fn unsupported<T>(reason: &'static str) -> Result<T> {
    Err(Error::Unsupported(reason))
}

/// Whether the file has the ADX magic and the copyright string where `adx_probe` looks for it: the content check that
/// names the container in [`crate::probe::detect`] (after the MP4 box types and the stronger formats).
///
/// # Errors
///
/// [`Error::Io`] when the source fails.
pub fn is_adx(source: &mut dyn ByteSource) -> Result<bool> {
    let len = source.len();
    if len < PREFIX_BYTES as u64 {
        return Ok(false);
    }
    let mut prefix = [0u8; PREFIX_BYTES];
    source.read_exact_at(0, &mut prefix)?;
    let [0x80, 0x00, n_high, n_low] = prefix else {
        return Ok(false);
    };
    let offset = u64::from(u16::from_be_bytes([n_high, n_low]));
    if offset < PROBE_MIN_OFFSET || offset + 4 > len {
        return Ok(false);
    }
    let mut copyright = [0u8; COPYRIGHT.len()];
    source.read_exact_at(offset - 2, &mut copyright)?;
    Ok(&copyright == COPYRIGHT)
}

/// Probes an ADX file.
///
/// # Errors
///
/// [`Error::Unsupported`] for every shape described in the module documentation; [`Error::Malformed`] for a header
/// [`adx_header::parse`] refuses; [`Error::Io`] for a failing source.
pub fn probe(source: &mut dyn ByteSource) -> Result<ProbeResult> {
    let len = source.len();
    if len < PREFIX_BYTES as u64 {
        return unsupported("a file too short for the ADX probe");
    }
    let mut prefix = [0u8; PREFIX_BYTES];
    source.read_exact_at(0, &mut prefix)?;
    let header_bytes = usize::from(u16::from_be_bytes([prefix[2], prefix[3]])) + 4;
    let header_len = u64::try_from(header_bytes).unwrap_or(u64::MAX);
    if len < header_len {
        return unsupported("a file shorter than its ADX header");
    }
    let mut header_data = vec![0u8; header_bytes];
    source.read_exact_at(0, &mut header_data)?;
    let header = adx_header::parse(&header_data)?;
    if header.channels > MAX_SERVED_CHANNELS {
        return unsupported("more than two ADX channels");
    }
    let channels = u64::from(header.channels);
    let packet_bytes = BLOCK_BYTES * channels;
    let audio_bytes = len - header_len;
    if audio_bytes == 0 {
        return unsupported("no ADX audio");
    }
    // The reference's stereo files end with one channel's block (18 bytes) after the last whole packet; ffprobe counts it
    // as a packet (`duration_ts` = the packets, the last one partial), though the demuxer returns no packet for it. Any
    // other remainder is left to ffprobe.
    let remainder = audio_bytes % packet_bytes;
    if remainder != 0 && !(channels == 2 && remainder == BLOCK_BYTES) {
        return unsupported("an ADX audio size that is not a whole number of packets");
    }
    let packets = audio_bytes.div_ceil(packet_bytes);
    let frames = packets * SAMPLES_PER_PACKET;
    let rate = header.sample_rate;
    let Some(duration_us) = TimeValue::new(frames, rate).in_units(1_000_000) else {
        return unsupported("a duration that does not fit");
    };
    if duration_us == 0 {
        return unsupported("a duration under a microsecond");
    }
    // `ic->bit_rate`: the file's bits over its duration, as a double truncated to an integer.
    let format_bit_rate = (len as f64 * 8.0 * 1_000_000.0 / duration_us as f64) as u64;
    let time_base = reduced(SAMPLES_PER_PACKET, u64::from(rate));
    let codec = CodecId::AdpcmAdx;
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
        duration: Some(TimeValue {
            ticks: packets,
            time_base,
        }),
        language: None,
        disposition: Disposition::default(),
        bit_rate: Some(header.bit_rate),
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
            duration_ts: Some(packets),
            extradata_size: header_bytes,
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
            container: Container::Adx,
            duration: Some(TimeValue::new(duration_us, 1_000_000)),
            bit_rate: Some(format_bit_rate),
            probe_score: Some(u32::from(adx_header::PROBE_MAX)),
            start_time: Some(TimeValue::new(0, 1_000_000)),
            tags: Vec::new(),
            tags_complete: true,
            attachments_complete: true,
        },
        streams: vec![stream],
        chapters: Vec::new(),
        chapters_complete: true,
        analysis_needed: Some(AnalysisNeeded {
            bytes: header_len + packet_bytes,
            micros: 0,
        }),
    })
}

/// `num / den` reduced by their greatest common divisor, as `avpriv_set_pts_info` leaves the time base.
fn reduced(num: u64, den: u64) -> Rational {
    let (mut a, mut b) = (num, den);
    while b != 0 {
        (a, b) = (b, a % b);
    }
    Rational {
        num: num / a.max(1),
        den: den / a.max(1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::SliceSource;

    const MONO: &[u8] = include_bytes!("../tests/fixtures/adx/h288_mono_22k.adx");
    const STEREO: &[u8] = include_bytes!("../tests/fixtures/adx/h288_st_22k.adx");
    const STEREO_CUT_BLOCK: &[u8] = include_bytes!("../tests/fixtures/adx/h288_st_cut_block.adx");

    fn probed(bytes: &[u8]) -> ProbeResult {
        probe(&mut SliceSource::new(bytes)).expect("a served file")
    }

    #[test]
    fn the_header_gives_codec_rate_channels_and_packets() {
        let result = probed(MONO);
        assert_eq!(
            (result.format.container, result.format.probe_score),
            (Container::Adx, Some(75))
        );
        let stream = result.streams.first().expect("one stream");
        assert!(matches!(stream.codec, CodecId::AdpcmAdx));
        assert_eq!((stream.sample_rate, stream.channels), (Some(22050), Some(1)));
        assert_eq!(stream.duration.as_ref().map(|d| d.ticks), Some(139));
        assert_eq!(stream.bit_rate, Some(99225));
    }

    #[test]
    fn a_stereo_file_ends_with_one_channel_block_and_still_counts_it() {
        let stream = probed(STEREO).streams.into_iter().next().expect("one stream");
        assert_eq!(stream.channels, Some(2));
        assert_eq!(stream.duration.as_ref().map(|d| d.ticks), Some(139));
        assert_eq!(
            probed(STEREO_CUT_BLOCK)
                .streams
                .first()
                .and_then(|s| s.duration.as_ref().map(|d| d.ticks)),
            Some(138)
        );
    }

    #[test]
    fn an_audio_size_that_is_not_a_whole_number_of_packets_is_left_to_ffprobe() {
        let mut extended = MONO.to_vec();
        extended.push(0);
        assert!(matches!(
            probe(&mut SliceSource::new(&extended)),
            Err(Error::Unsupported(text)) if text.contains("not a whole number of packets")
        ));
        assert!(probe(&mut SliceSource::new(b"\x80\x00\x00\x20")).is_err());
    }

    #[test]
    fn the_detector_needs_the_copyright_string_at_the_header_offset() {
        assert!(is_adx(&mut SliceSource::new(MONO)).expect("readable"));
        let mut broken = MONO.to_vec();
        broken[30] = b'x';
        assert!(!is_adx(&mut SliceSource::new(&broken)).expect("readable"));
        assert!(!is_adx(&mut SliceSource::new(b"\x80")).expect("readable"));
    }

    #[test]
    fn every_prefix_of_a_served_file_is_handled_without_a_panic() {
        for cut in 0..MONO.len().min(300) {
            let _ = probe(&mut SliceSource::new(MONO.get(..cut).unwrap_or_default()));
        }
    }

    proptest::proptest! {
        #[test]
        fn random_bytes_after_a_header_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..300)) {
            let mut data = MONO[..36].to_vec();
            data.extend(bytes);
            let _ = probe(&mut SliceSource::new(&data));
            let _ = is_adx(&mut SliceSource::new(&data));
        }
    }
}
