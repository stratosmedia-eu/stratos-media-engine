// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2003 Fabrice Bellard
// Copyright (c) 2000, 2001, 2002 Fabrice Bellard
// Copyright (c) Stratos Contributors. Modified: ported to Rust as the MP3 probe, 2026-10-29.
// Derived from: ffmpeg/libavformat/mp3dec.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/demux.c @ 1041abdc962f

//! The MP3 probe (card C of the wiring plan): what `libavformat/mp3dec.c` and the stream analysis make of a file
//! that starts with optional ID3v2 tags and a Xing or Info tag frame, followed by Layer 3 frames.
//!
//! **Served:** that shape, with ID3v2.3/2.4 text and comment tags ([`id3`]) or an ID3v1 tag at the end, the duration,
//! start time and bit rate from the Xing/Info tag (CBR or VBR), the encoder string when the tag's CRC holds, and
//! ffprobe's `probe_score` ([`scan`]). **Falls back** ([`Error::Unsupported`] with the reason): a file without a
//! Xing/Info tag (its duration and bit rate come from the decoder's analysis), VBRI, ReplayGain in the tag or in
//! ID3v2, pictures and other ID3v2 frames, junk before the frames, MPEG Layer 1 and 2, and every inconsistency
//! between the tag frame and the frames after it.

use crate::codec::CodecId;
use crate::malformed::{Error, Result};
use crate::mp3_vbr_tag::{info_tag_crc_matches, parse_xing};
use crate::mpeg_audio_header::MpegAudioHeader;
use crate::probe::{
    AnalysisNeeded, Container, Disposition, FormatInfo, ProbeResult, Rational, StreamExtra, StreamInfo, StreamKind,
    TimeValue,
};
use crate::source::ByteSource;

pub mod id3;
pub mod scan;

/// The time base of every MP3 stream: the least common multiple of the sample rates (`mp3_read_header`).
pub(crate) const TIME_BASE_DEN: u64 = 14_112_000;
/// Bytes read from the first frame: the header, the tag area and the Info tag with its CRC (at most about 250).
const FIRST_FRAME_BYTES: usize = 512;
/// The ID3v1 tag size.
const ID3V1_BYTES: u64 = 128;

fn unsupported<T>(reason: &'static str) -> Result<T> {
    Err(Error::Unsupported(reason))
}

fn read_at(source: &mut dyn ByteSource, offset: u64, wanted: usize) -> Result<Vec<u8>> {
    let available = source.len().saturating_sub(offset);
    let count = usize::try_from(available).map_or(wanted, |a| a.min(wanted));
    let mut bytes = vec![0u8; count];
    source.read_exact_at(offset, &mut bytes)?;
    Ok(bytes)
}

/// `ff_id3v1_read`: the tags of a trailing ID3v1 block, in FFmpeg's order, when the file has one.
pub(crate) fn id3v1_entries(source: &mut dyn ByteSource) -> Result<Vec<(String, String)>> {
    let len = source.len();
    if len <= ID3V1_BYTES {
        return Ok(Vec::new());
    }
    let block = read_at(source, len - ID3V1_BYTES, ID3V1_BYTES as usize)?;
    let Some(tags) = crate::id3v1::parse_tag(&block)? else {
        return Ok(Vec::new());
    };
    let mut entries = Vec::new();
    for (key, value) in [
        ("title", tags.title),
        ("artist", tags.artist),
        ("album", tags.album),
        ("date", tags.date),
        ("comment", tags.comment),
        ("track", tags.track.map(|t| t.to_string())),
        ("genre", tags.genre.map(str::to_owned)),
    ] {
        if let Some(value) = value {
            // The module decodes with replacement characters; FFmpeg keeps the raw bytes.
            if value.contains('\u{fffd}') {
                return unsupported("an ID3v1 field that is not UTF-8");
            }
            entries.push((key.to_owned(), value));
        }
    }
    Ok(entries)
}

/// `check()` of `mp3dec.c` for two consecutive frames at `offset`: the first header and its size.
fn consecutive_frames(source: &mut dyn ByteSource, offset: u64) -> Result<Option<MpegAudioHeader>> {
    let probe = read_at(source, offset, 4096 + 4)?;
    let Some((first, word, size)) = scan::frame_header(&probe, 0) else {
        return Ok(None);
    };
    let second = read_at(source, offset + size as u64, 4)?;
    let Some((_, next, _)) = scan::frame_header(&second, 0) else {
        return Ok(None);
    };
    Ok((word & scan::MP3_MASK == next & scan::MP3_MASK).then_some(first))
}

/// Probes an MP3 file.
///
/// # Errors
///
/// [`Error::Unsupported`] for every shape described in the module documentation; [`Error::Io`] for a failing source.
pub fn probe(source: &mut dyn ByteSource) -> Result<ProbeResult> {
    let len = source.len();
    let id3 = id3::read(source)?;
    let Some(detected) = scan::detect(source)? else {
        return unsupported("the file does not score as MP3 from its bytes");
    };
    let off = id3.end;

    // The tag frame.
    let head = read_at(source, off, FIRST_FRAME_BYTES)?;
    let Some((tag_header, _, tag_frame_size)) = scan::frame_header(&head, 0) else {
        return unsupported("no MPEG audio frame right after the ID3v2 tags");
    };
    if tag_header.layer != 3 {
        return unsupported("MPEG audio layer 1 or 2");
    }
    let lsf = tag_header.version_id != 3;
    let mono = tag_header.channels == 1;
    let skip = match (lsf, mono) {
        (false, false) => 32,
        (false, true) => 17,
        (true, false) => 17,
        (true, true) => 9,
    };
    let tag_offset = 4 + skip;
    if head.get(36..40) == Some(b"VBRI".as_slice()) {
        return unsupported("a VBRI tag");
    }
    let Some(tag_bytes) = head.get(tag_offset..) else {
        return unsupported("a first frame too short for a Xing or Info tag");
    };
    let xing = match parse_xing(tag_bytes) {
        Ok(tag) => tag,
        Err(_) => return unsupported("no readable Xing or Info tag in the first frame"),
    };
    let spf: u64 = if lsf { 576 } else { 1152 };
    let sample_rate = u64::from(tag_header.sample_rate);
    if sample_rate == 0 || TIME_BASE_DEN % sample_rate != 0 {
        return unsupported("a sample rate that does not divide the MP3 time base");
    }
    let tick = TIME_BASE_DEN / sample_rate;

    // `mp3_parse_info_tag`: frames and size, the concatenation check.
    let mut frames = u64::from(xing.frames.unwrap_or(0));
    let header_size = u64::from(xing.bytes.unwrap_or(0));
    let after_header = len.saturating_sub(off + 4);
    if after_header != 0 && header_size != 0 {
        let (low, high) = (after_header.min(header_size), after_header.max(header_size));
        if after_header > header_size && high - low > low >> 4 {
            frames = 0;
        }
    }
    if frames == 0 {
        return unsupported("a Xing or Info tag without a usable frame count");
    }
    let (start_pad, end_pad) = (
        u64::from(xing.encoder_delay.unwrap_or(0)),
        u64::from(xing.end_padding.unwrap_or(0)),
    );
    let full = frames * spf;
    let Some(samples) = full.checked_sub(start_pad + end_pad).filter(|&s| s > 0) else {
        return unsupported("padding longer than the frames");
    };
    let duration_ts = samples * tick;
    let start_pts = if xing.encoder_delay.is_some() {
        (start_pad + 528 + 1) * tick
    } else {
        0
    };

    // The frames after the tag frame.
    let audio_at = off + tag_frame_size as u64;
    let Some(audio) = consecutive_frames(source, audio_at)? else {
        return unsupported("no two consecutive MPEG audio frames right after the tag frame");
    };
    if audio.layer != 3
        || audio.sample_rate != tag_header.sample_rate
        || audio.channels != tag_header.channels
        || audio.version_id != tag_header.version_id
    {
        return unsupported("the frames after the tag frame differ from the tag frame");
    }

    // Replay gain side data is not modelled.
    let crc_ok = info_tag_crc_matches(&head, tag_offset).unwrap_or(false);
    if crc_ok && (xing.radio_gain.is_some() || xing.audiophile_gain.is_some() || xing.replay_gain_peak != 0) {
        return unsupported("ReplayGain in the Info tag");
    }
    let mut stream_tags = Vec::new();
    if crc_ok {
        if xing.encoder.is_empty() || !xing.encoder.bytes().all(|b| b.is_ascii_graphic() || b == b' ') {
            return unsupported("an Info tag encoder string that is empty or not plain text");
        }
        stream_tags.push(("encoder".to_owned(), xing.encoder.clone()));
    }

    // The bit rate: from the tag for VBR, from the frame header for CBR.
    let bit_rate = if header_size != 0 && !xing.is_info {
        let wide = u128::from(header_size) * 8 * u128::from(sample_rate);
        u64::try_from((wide + u128::from(full) / 2) / u128::from(full)).unwrap_or(0)
    } else if xing.is_info {
        u64::from(audio.bit_rate.unwrap_or(0))
    } else {
        return unsupported("a VBR Xing tag without a file size");
    };
    if bit_rate == 0 {
        return unsupported("no bit rate");
    }

    let mut tags = id3.entries;
    if tags.is_empty() {
        tags = id3v1_entries(source)?;
    }

    let micros = |ticks: u64| TimeValue::new(ticks, TIME_BASE_DEN as u32).in_units(1_000_000);
    let (Some(start_us), Some(duration_us)) = (micros(start_pts), micros(duration_ts)) else {
        return unsupported("times that do not fit");
    };
    if duration_us == 0 {
        return unsupported("a duration under a microsecond");
    }
    // `ic->bit_rate`: the file's bits over its duration, as a double truncated to an integer.
    let format_bit_rate = (len as f64 * 8.0 * 1_000_000.0 / duration_us as f64) as u64;

    let stream = audio_stream(&audio, start_pts, duration_ts, bit_rate, stream_tags);
    Ok(ProbeResult {
        format: FormatInfo {
            container: Container::Mp3,
            duration: Some(TimeValue::new(duration_us, 1_000_000)),
            bit_rate: Some(format_bit_rate),
            probe_score: Some(detected.score),
            start_time: Some(TimeValue::new(start_us, 1_000_000)),
            tags,
            tags_complete: true,
            attachments_complete: true,
        },
        streams: vec![stream],
        chapters: Vec::new(),
        chapters_complete: true,
        analysis_needed: Some(AnalysisNeeded {
            bytes: detected.window as u64,
            micros: 0,
        }),
    })
}

pub(crate) fn audio_stream(
    audio: &MpegAudioHeader,
    start_pts: u64,
    duration_ts: u64,
    bit_rate: u64,
    stream_tags: Vec<(String, String)>,
) -> StreamInfo {
    let mono = audio.channels == 1;
    let time_base = Rational {
        num: 1,
        den: TIME_BASE_DEN,
    };
    StreamInfo {
        index: 0,
        kind: StreamKind::Audio,
        codec: CodecId::Mp3,
        profile: None,
        width: None,
        height: None,
        pix_fmt: None,
        sample_rate: Some(audio.sample_rate),
        channels: Some(u32::from(audio.channels)),
        channel_layout: Some(if mono { "mono" } else { "stereo" }),
        level: None,
        bits_per_raw_sample: None,
        nal_length_size: None,
        codec_tag: 0,
        r_frame_rate: Some(Rational { num: 0, den: 0 }),
        avg_frame_rate: Some(Rational { num: 0, den: 0 }),
        time_base,
        duration: Some(TimeValue {
            ticks: duration_ts,
            time_base,
        }),
        language: None,
        disposition: Disposition::default(),
        bit_rate: Some(bit_rate),
        nb_frames: None,
        tags: stream_tags,
        tags_complete: true,
        side_data: Vec::new(),
        side_data_absent: true,
        ffprobe_extra: Some(StreamExtra {
            codec_long_name: "MP3 (MPEG audio layer 3)",
            mime_codec_string: "mp4a.40.34".to_owned(),
            coded_size: None,
            has_b_frames: None,
            chroma_location: None,
            sample_fmt: Some("fltp"),
            bits_per_sample: 0,
            initial_padding: 0,
            id: None,
            start_pts,
            duration_ts: Some(duration_ts),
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
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::SliceSource;

    #[test]
    fn the_info_tag_crc_decides_the_encoder_tag() {
        let with = probe(&mut SliceSource::new(include_bytes!(
            "../../tests/fixtures/mp3/mp3_stereo.mp3"
        )))
        .unwrap();
        assert_eq!(
            with.streams.first().map(|s| s.tags.clone()),
            Some(vec![("encoder".to_owned(), "Lavc62.28".to_owned())])
        );
        // A damaged Info tag (one byte inside the CRC's range) no longer vouches for the encoder string.
        let mut bytes = include_bytes!("../../tests/fixtures/mp3/mp3_stereo.mp3").to_vec();
        let at = bytes.windows(4).position(|w| w == b"Info").unwrap() + 10;
        bytes[at] ^= 0x55;
        let without = probe(&mut SliceSource::new(&bytes)).unwrap();
        assert_eq!(without.streams.first().map(|s| s.tags.len()), Some(0));
    }

    #[test]
    fn id3v1_is_read_only_without_id3v2_tags() {
        let v1 = probe(&mut SliceSource::new(include_bytes!(
            "../../tests/fixtures/mp3/mp3_id3v1.mp3"
        )))
        .unwrap();
        let keys: Vec<&str> = v1.format.tags.iter().map(|t| t.0.as_str()).collect();
        assert_eq!(keys, ["title", "artist", "album", "date", "comment", "track", "genre"]);
    }

    #[test]
    fn the_container_is_named_from_the_first_bytes() {
        let mut tagged = SliceSource::new(b"ID3\x04\0\0\0\0\0\0");
        assert_eq!(crate::probe::detect(&mut tagged).ok(), Some(Container::Mp3));
        let mut frame = SliceSource::new(&[0xff, 0xfb, 0x90, 0x00]);
        assert_eq!(crate::probe::detect(&mut frame).ok(), Some(Container::Mp3));
    }

    proptest::proptest! {
        #[test]
        fn random_bytes_after_a_valid_frame_header_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..2048)) {
            let mut data = vec![0xff, 0xfb, 0x90, 0x00];
            data.extend(bytes);
            let _ = probe(&mut SliceSource::new(&data));
        }
    }
}
