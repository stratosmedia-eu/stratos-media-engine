// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2005 Vidar Madsen
// Copyright (c) Stratos Contributors. Modified: ported the Yamaha SMAF probe rules to Rust, 2026-11-02.
// Derived from: ffmpeg/libavformat/mmf.c @ 1041abdc962f

//! The Yamaha SMAF probe: what `mmf_probe` and `mmf_read_header` make of a `.mmf` file with ADPCM.
//!
//! **Served:** a SMAF file ([`mmf_header::parse`]) whose track is one of the five rates, mono or stereo, with ADPCM data
//! after the header. The codec is `adpcm_yamaha` (mono or stereo, `s16`, `bits_per_sample` 4); the stream's bit rate is the
//! rate times four. The reader sets no duration, so ffprobe estimates it from the file size: the audio bytes after the
//! header (the file size minus the `Awa` body start) times 8 over the bit rate, which is two samples per byte at every
//! rate, in samples of the stream's time base (the rate). Cut and extended files follow the same rule (the file size counts).
//! **Falls back** ([`Error::Unsupported`] with the reason): a header the reader refuses, a header larger than
//! [`MAX_HEADER_BYTES`], a file with no data after the header, and a MIDI-like track.

use crate::codec::CodecId;
use crate::malformed::{Error, Result};
use crate::mmf_header;
use crate::probe::{
    Container, Disposition, FormatInfo, ProbeResult, Rational, StreamExtra, StreamInfo, StreamKind, TimeValue,
};
use crate::source::ByteSource;

/// The largest prefix read for the chunks before the `Awa` body. The reference's own files keep the header far smaller;
/// a larger one falls back, so an untrusted file cannot make the probe read much.
const MAX_HEADER_BYTES: u64 = 64 * 1024;
/// Samples of ADPCM per byte: two 4-bit samples (`bits_per_coded_sample` 4).
const SAMPLES_PER_BYTE: u64 = 2;

fn unsupported<T>(reason: &'static str) -> Result<T> {
    Err(Error::Unsupported(reason))
}

/// Probes a SMAF file.
///
/// # Errors
///
/// [`Error::Unsupported`] for every shape described in the module documentation; [`Error::Malformed`] for a header
/// [`mmf_header::parse`] refuses; [`Error::Io`] for a failing source.
pub fn probe(source: &mut dyn ByteSource) -> Result<ProbeResult> {
    let len = source.len();
    let read = len.min(MAX_HEADER_BYTES);
    let mut prefix = vec![0u8; usize::try_from(read).unwrap_or(0)];
    source.read_exact_at(0, &mut prefix)?;
    if mmf_header::probe_score(&prefix) == 0 {
        return unsupported("a SMAF header the reader's probe refuses");
    }
    let header = mmf_header::parse(&prefix)?;
    if header.data_offset >= len {
        return unsupported("no SMAF data after the header");
    }
    let data_bytes = len - header.data_offset;
    let ticks = data_bytes
        .checked_mul(SAMPLES_PER_BYTE)
        .ok_or(Error::Unsupported("a SMAF duration that does not fit"))?;
    let Some(duration_us) = TimeValue::new(ticks, header.sample_rate).in_units(1_000_000) else {
        return unsupported("a duration that does not fit");
    };
    if duration_us == 0 {
        return unsupported("a duration under a microsecond");
    }
    // `ic->bit_rate`: the file's bits over its duration, as a double truncated to an integer.
    let format_bit_rate = (len as f64 * 8.0 * 1_000_000.0 / duration_us as f64) as u64;
    let time_base = Rational {
        num: 1,
        den: u64::from(header.sample_rate),
    };
    let codec = CodecId::AdpcmYamaha;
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
        channel_layout: Some(if header.channels == 2 { "stereo" } else { "mono" }),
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
            sample_fmt: Some("s16"),
            bits_per_sample: 4,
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
            container: Container::Mmf,
            duration: Some(TimeValue::new(duration_us, 1_000_000)),
            bit_rate: Some(format_bit_rate),
            probe_score: Some(u32::from(mmf_header::PROBE_MAX)),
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

    const MONO: &[u8] = include_bytes!("../tests/fixtures/mmf/r22k.mmf");
    const STEREO: &[u8] = include_bytes!("../tests/fixtures/mmf/st22k.mmf");

    fn probed(bytes: &[u8]) -> ProbeResult {
        probe(&mut SliceSource::new(bytes)).expect("a served file")
    }

    #[test]
    fn the_track_gives_codec_rate_channels_and_two_samples_per_byte() {
        let result = probed(MONO);
        assert_eq!(result.format.container, Container::Mmf);
        let stream = result.streams.first().expect("one stream");
        assert!(matches!(stream.codec, CodecId::AdpcmYamaha));
        assert_eq!((stream.sample_rate, stream.channels), (Some(22050), Some(1)));
        // 6236 bytes minus the 92-byte header: 6144 bytes of ADPCM, two samples each.
        assert_eq!(stream.duration.as_ref().map(|d| d.ticks), Some(12288));
        assert_eq!(stream.bit_rate, Some(88200));
    }

    #[test]
    fn a_stereo_track_keeps_the_same_rule() {
        let stream = probed(STEREO).streams.into_iter().next().expect("one stream");
        assert_eq!((stream.channels, stream.channel_layout), (Some(2), Some("stereo")));
        assert_eq!(stream.duration.as_ref().map(|d| d.ticks), Some(14336));
    }

    #[test]
    fn a_file_with_no_data_after_the_header_is_left_to_ffprobe() {
        let header_end = MONO.windows(3).position(|w| w == b"Awa").expect("Awa chunk") + 8;
        assert!(matches!(
            probe(&mut SliceSource::new(&MONO[..header_end])),
            Err(Error::Unsupported(text)) if text.contains("no SMAF data")
        ));
    }

    #[test]
    fn a_file_without_the_smaf_magic_is_refused() {
        let mut bad = MONO.to_vec();
        bad[8] = b'X';
        assert!(matches!(
            probe(&mut SliceSource::new(&bad)),
            Err(Error::Unsupported(text)) if text.contains("probe refuses")
        ));
    }

    #[test]
    fn every_prefix_of_a_served_file_is_handled_without_a_panic() {
        for cut in 0..MONO.len().min(400) {
            let _ = probe(&mut SliceSource::new(MONO.get(..cut).unwrap_or_default()));
        }
    }

    proptest::proptest! {
        #[test]
        fn random_bytes_after_the_magic_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..300)) {
            let mut data = MONO[..26].to_vec();
            data.extend(bytes);
            let _ = probe(&mut SliceSource::new(&data));
        }
    }
}
