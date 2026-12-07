// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2006 Patrick Guimond
// Copyright (c) Stratos Contributors. Modified: ported to Rust as the AIFF probe, 2026-10-30.
// Derived from: ffmpeg/libavformat/aiffdec.c @ 1041abdc962f

//! The AIFF probe: what `aiff_probe` and `aiff_read_header` make of an AIFF or AIFC file with PCM.
//!
//! **Served:** a `FORM` of type `AIFF` or `AIFC` with one `COMM`, one `SSND` after it, the text chunks `NAME`, `AUTH`, `(c) `
//! and `ANNO` (the tags `title`, `author`, `copyright` and `comment`), a `CHAN` chunk that names a layout of the stream's channel count
//! (the same layout tags and bitmaps as MOV), and chunks FFmpeg skips; 8-bit signed and unsigned, 16, 24 and 32-bit integer,
//! 32 and 64-bit float, A-law and mu-law (`aiff_header::parse` has the compression types). The duration is the frame count
//! of the `COMM` chunk. **Falls back** ([`Error::Unsupported`] with the reason): every other codec, an `ID3 ` chunk, `FVER`
//! with a version other than AIFC 1, `wave` and `APCM`, a `COMM` after the sound data, a text chunk
//! that is empty or not UTF-8, a layout that names none, no frames, and a sound chunk that runs past the end of the file.

use crate::aiff_header;
use crate::codec::CodecId;
use crate::malformed::{Error, Result};
use crate::probe::{
    AnalysisNeeded, Container, Disposition, FormatInfo, ProbeResult, Rational, StreamExtra, StreamInfo, StreamKind,
    TimeValue,
};
use crate::source::ByteSource;
use crate::tag_list::{TagList, c_string};

/// Most chunks walked.
const MAX_CHUNKS: usize = 4096;
/// Largest text or `CHAN` chunk read.
const MAX_CHUNK_BYTES: u64 = 1 << 20;
/// `AIFF_C_VERSION1`, the only `FVER` value read.
const AIFC_VERSION_1: u32 = 0xA280_5140;

fn unsupported<T>(reason: &'static str) -> Result<T> {
    Err(Error::Unsupported(reason))
}

/// The codec of an `aiff_header` name: codec, `sample_fmt`, bits of the codec, whether the raw depth is printed.
fn codec_of(name: &str) -> Option<(CodecId, &'static str, u32, bool)> {
    Some(match name {
        "pcm_u8" => (CodecId::PcmU8, "u8", 8, false),
        "pcm_s8" => (CodecId::PcmS8, "u8", 8, false),
        "pcm_s16be" => (CodecId::PcmS16be, "s16", 16, false),
        "pcm_s16le" => (CodecId::PcmS16le, "s16", 16, false),
        "pcm_s24be" => (CodecId::PcmS24be, "s32", 24, true),
        "pcm_s32be" => (CodecId::PcmS32be, "s32", 32, true),
        "pcm_f32be" => (CodecId::PcmF32be, "flt", 32, false),
        "pcm_f64be" => (CodecId::PcmF64be, "dbl", 64, false),
        "pcm_alaw" => (CodecId::PcmAlaw, "s16", 8, false),
        "pcm_mulaw" => (CodecId::PcmMulaw, "s16", 8, false),
        _ => return None,
    })
}

/// Probes an AIFF or AIFC file.
///
/// # Errors
///
/// [`Error::Unsupported`] for every shape described in the module documentation; [`Error::Io`] for a failing source.
pub fn probe(source: &mut dyn ByteSource) -> Result<ProbeResult> {
    let len = source.len();
    let mut form = [0u8; 12];
    if len < 12 {
        return unsupported("a file too short for the AIFF probe");
    }
    source.read_exact_at(0, &mut form)?;
    if form.get(..4) != Some(b"FORM".as_slice()) || !matches!(form.get(8..12), Some(b"AIFF" | b"AIFC")) {
        return unsupported("a FORM that is not AIFF or AIFC");
    }
    let form_size = u32::from_be_bytes([form[4], form[5], form[6], form[7]]);
    if form_size < 4 {
        return unsupported("a FORM size under 4");
    }
    let mut remaining = i64::from(form_size) - 4;
    let mut position = 12u64;
    let mut comm_at: Option<u64> = None;
    let mut ssnd: Option<(u64, u64)> = None;
    let mut chan: Option<Vec<u8>> = None;
    let mut tags = TagList::default();
    for _ in 0..MAX_CHUNKS {
        if remaining <= 0 {
            break;
        }
        if position.saturating_add(8) > len {
            if comm_at.is_some() && ssnd.is_some() {
                break;
            }
            return unsupported("the chunks end before the COMM and SSND chunks");
        }
        let mut head = [0u8; 8];
        source.read_exact_at(position, &mut head)?;
        let tag: [u8; 4] = [head[0], head[1], head[2], head[3]];
        let size = u64::from(u32::from_be_bytes([head[4], head[5], head[6], head[7]]));
        let body = position + 8;
        remaining -= i64::try_from(size).unwrap_or(i64::MAX).saturating_add(8);
        match &tag {
            b"COMM" => {
                if comm_at.is_some() {
                    return unsupported("a second COMM chunk");
                }
                if ssnd.is_some() {
                    return unsupported("a COMM chunk after the sound data");
                }
                comm_at = Some(position);
            }
            b"SSND" => {
                if ssnd.is_some() {
                    return unsupported("a second SSND chunk");
                }
                ssnd = Some((body, size));
            }
            b"NAME" | b"AUTH" | b"(c) " | b"ANNO" => {
                if size == 0 || size > MAX_CHUNK_BYTES || body + size > len {
                    return unsupported("a text chunk that is empty, too big or cut");
                }
                let key = match &tag {
                    b"NAME" => "title",
                    b"AUTH" => "author",
                    b"(c) " => "copyright",
                    _ => "comment",
                };
                let mut text = vec![0u8; usize::try_from(size).unwrap_or(0)];
                source.read_exact_at(body, &mut text)?;
                match c_string(&text) {
                    Some(value) if !value.is_empty() => tags.set(key, value),
                    _ => return unsupported("a text chunk that is empty or not UTF-8"),
                }
            }
            b"CHAN" => {
                if chan.is_some() {
                    return unsupported("a second CHAN chunk");
                }
                if size > MAX_CHUNK_BYTES || body + size > len {
                    return unsupported("a CHAN chunk that is too big or cut");
                }
                let mut bytes = vec![0u8; usize::try_from(size).unwrap_or(0)];
                source.read_exact_at(body, &mut bytes)?;
                chan = Some(bytes);
            }
            b"FVER" => {
                let mut version = [0u8; 4];
                if size < 4 || body + 4 > len {
                    return unsupported("an FVER chunk that is cut");
                }
                source.read_exact_at(body, &mut version)?;
                if u32::from_be_bytes(version) != AIFC_VERSION_1 {
                    return unsupported("an FVER version other than AIFC 1");
                }
            }
            b"ID3 " | b"wave" | b"APCM" => return unsupported("an ID3, wave or APCM chunk"),
            [0, 0, 0, 0] if comm_at.is_some() && ssnd.is_some() => break,
            _ => {}
        }
        if size & 1 == 1 {
            remaining -= 1;
        }
        position = body.saturating_add(size).saturating_add(size & 1);
    }
    let (Some(comm_at), Some((sound_at, sound_size))) = (comm_at, ssnd) else {
        return unsupported("no COMM or SSND chunk");
    };
    if sound_at.saturating_add(sound_size) > len {
        return unsupported("a sound chunk that runs past the end of the file");
    }

    // `aiff_header::parse` reads the chunks up to the SSND header; the sound data itself is not needed.
    let prefix_len = usize::try_from(sound_at.max(comm_at + 8 + 40) + 8).unwrap_or(usize::MAX);
    let mut prefix = vec![0u8; prefix_len.min(usize::try_from(len).unwrap_or(usize::MAX))];
    source.read_exact_at(0, &mut prefix)?;
    let header =
        aiff_header::parse(&prefix).map_err(|_| Error::Unsupported("a COMM chunk this reader does not model"))?;
    let Some((codec, sample_fmt, codec_bits, raw_bits)) = codec_of(header.codec_name) else {
        return unsupported("a codec other than PCM");
    };
    if header.frame_count == 0 {
        return unsupported("no frames");
    }
    let channel_layout = match &chan {
        None => None,
        Some(bytes) => {
            let mut payload = vec![0u8; 4];
            payload.extend_from_slice(bytes);
            // The layout names its own channel count (before or after the COMM chunk); it must be the stream's.
            match crate::mp4::chan::parse_chan_box(&payload, None) {
                Ok(layout) if u16::from(layout.channels) == header.channels => match layout.ffprobe_name() {
                    Some(name) => Some(name),
                    None => return unsupported("a CHAN layout that names none"),
                },
                _ => {
                    return unsupported(
                        "a CHAN chunk this reader does not model or that disagrees with the COMM chunk",
                    );
                }
            }
        }
    };

    let frames = u64::from(header.frame_count);
    let rate = header.sample_rate;
    let Some(duration_us) = TimeValue::new(frames, rate).in_units(1_000_000) else {
        return unsupported("a duration that does not fit");
    };
    if duration_us == 0 {
        return unsupported("a duration under a microsecond");
    }
    // `ic->bit_rate`: the file's bits over its duration, as a double truncated to an integer.
    let format_bit_rate = (len as f64 * 8.0 * 1_000_000.0 / duration_us as f64) as u64;
    let time_base = Rational {
        num: 1,
        den: u64::from(rate),
    };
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
        channels: Some(u32::from(header.channels)),
        channel_layout,
        level: None,
        bits_per_raw_sample: raw_bits.then_some(codec_bits),
        nal_length_size: None,
        codec_tag: header.compression_type.map_or(0, u32::from_le_bytes),
        r_frame_rate: Some(Rational { num: 0, den: 0 }),
        avg_frame_rate: Some(Rational { num: 0, den: 0 }),
        time_base,
        duration: Some(TimeValue {
            ticks: frames,
            time_base,
        }),
        language: None,
        disposition: Disposition::default(),
        bit_rate: Some(u64::from(rate) * u64::from(header.block_align) * 8),
        nb_frames: Some(frames),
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
            bits_per_sample: codec_bits,
            initial_padding: 0,
            id: None,
            start_pts: 0,
            duration_ts: Some(frames),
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
            container: Container::Aiff,
            duration: Some(TimeValue::new(duration_us, 1_000_000)),
            bit_rate: Some(format_bit_rate),
            probe_score: Some(100),
            start_time: Some(TimeValue::new(0, 1_000_000)),
            tags: tags.entries,
            tags_complete: tags.complete,
            attachments_complete: true,
        },
        streams: vec![stream],
        chapters: Vec::new(),
        chapters_complete: true,
        analysis_needed: Some(AnalysisNeeded {
            bytes: sound_at.saturating_add(u64::from(header.block_align).max(1) * 32),
            micros: 0,
        }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::SliceSource;

    const S16: &[u8] = include_bytes!("../tests/fixtures/aiff/aiff_s16be.aiff");
    const S24: &[u8] = include_bytes!("../tests/fixtures/aiff/aiff_s24be.aiff");
    const AIFC: &[u8] = include_bytes!("../tests/fixtures/aiff/aifc_s16le.aifc");

    fn probed(bytes: &[u8]) -> ProbeResult {
        probe(&mut SliceSource::new(bytes)).expect("a served file")
    }

    #[test]
    fn the_reference_files_give_the_codec_the_frame_count_as_duration_and_the_aifc_tag() {
        let result = probed(S16);
        assert_eq!(result.format.container, Container::Aiff);
        assert_eq!(result.format.probe_score, Some(100));
        let stream = result.streams.first().expect("one stream");
        assert_eq!(
            (&stream.codec, stream.codec_tag, stream.nb_frames),
            (&CodecId::PcmS16be, 0, Some(640))
        );
        assert_eq!(stream.duration.map(|d| d.ticks), Some(640));
        let s24 = probed(S24);
        assert_eq!(s24.streams.first().and_then(|s| s.bits_per_raw_sample), Some(24));
        let aifc = probed(AIFC);
        let stream = aifc.streams.first().expect("one stream");
        assert_eq!(
            (&stream.codec, stream.codec_tag),
            (&CodecId::PcmS16le, u32::from_le_bytes(*b"sowt"))
        );
    }

    #[test]
    fn other_forms_and_cut_files_are_unsupported() {
        assert!(probe(&mut SliceSource::new(b"FORM\0\0\0\x04AIFX")).is_err());
        let cut = S16.get(..S16.len() - 100).unwrap_or_default();
        assert!(matches!(
            probe(&mut SliceSource::new(cut)),
            Err(Error::Unsupported(text)) if text.contains("past the end")
        ));
        let mut id3 = S16.to_vec();
        id3.extend_from_slice(b"ID3 \0\0\0\0");
        assert!(
            probe(&mut SliceSource::new(&id3)).is_ok(),
            "an empty trailing chunk the FORM size does not reach"
        );
    }

    #[test]
    fn every_prefix_of_a_served_file_is_handled_without_a_panic() {
        for bytes in [S16, S24, AIFC] {
            for cut in 0..bytes.len().min(300) {
                let _ = probe(&mut SliceSource::new(bytes.get(..cut).unwrap_or_default()));
            }
        }
    }

    proptest::proptest! {
        #[test]
        fn random_chunks_after_the_form_header_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..600)) {
            let mut data = b"FORM\0\0\x04\0AIFF".to_vec();
            data.extend(bytes);
            let _ = probe(&mut SliceSource::new(&data));
        }
    }
}
