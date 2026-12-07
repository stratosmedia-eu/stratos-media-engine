// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2007 Justin Ruggles <justin.ruggles@gmail.com>
// Copyright (c) 2001 Fabrice Bellard
// Copyright (c) 2005 Alex Beregszaszi
// Copyright (c) 2003 Fabrice Bellard
// Copyright (c) 2003 Michael Niedermayer
// Copyright (c) Stratos Contributors. Modified: the raw AC-3/E-AC-3 probe over the analysis core, TS-01, 2026-11-19.
// Derived from: ffmpeg/libavformat/ac3dec.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/rawdec.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/aac_ac3_parser.c @ 1041abdc962f

//! Raw AC-3 and E-AC-3 files (TS-01): the first format probed through the stream analysis core ([`crate::analysis`]).
//!
//! **Naming the file** (`ac3_eac3_probe`, `ac3dec.c:31`): the reference scores a buffer that starts with seven or
//! more AC-3 frames in a row, each passing its CRC, at 51 (`AVPROBE_SCORE_EXTENSION + 1`) and names it `ac3`, or `eac3`
//! when a frame's `bsid` is above 10. [`is_raw_ac3`] checks exactly that from offset 0; a file with fewer frames or
//! anything before the first sync word gets a lower score in the reference and is left to it.
//!
//! **The analysis** (`ff_raw_audio_read_header`, `rawdec.c:54`): one audio stream, start 0, time base 1/90000, packets
//! from the full parser without timestamps, so the loop stops after `max_ts_probe` (50) packets, or at the end of a
//! shorter file (A7 §2: 50 frames for `ac3.ac3` and `eac3.eac3`). The duration then comes from the bit rate: file size
//! × 8 / the parser's mean bit rate over the parsed frames (`aac_ac3_parser.c:164-167`).
//!
//! **Served:** files whose frames in the analysis window (and the header after it, which the parser may have read)
//! share sample rate, channels, layout, bit rate and codec, all independent substream 0 frames: then the parser's mean
//! is that bit rate however many frames it averaged. **Falls back** ([`Error::Unsupported`]): a bit rate or layout that
//! changes, E-AC-3 dependent or extra substreams, a frame header the parser would have to resync on, and layouts
//! without an ffprobe name.

use crate::ac3_header::{self, Ac3Header};
use crate::analysis::timings::{self, StreamTimes};
use crate::analysis::{self, Packet, PacketSource, StreamSetup};
use crate::codec::CodecId;
use crate::malformed::{Error, Result};
use crate::probe::{
    AnalysisNeeded, Container, Disposition, FormatInfo, ProbeResult, Rational, StreamExtra, StreamInfo, StreamKind,
    TimeValue,
};
use crate::source::ByteSource;

/// Frames in a row from offset 0 that make the reference's score 51 (`first_frames >= 7`, `ac3dec.c:95`).
const PROBE_FRAMES: usize = 7;
/// `AVPROBE_SCORE_EXTENSION + 1`.
const PROBE_SCORE: u32 = 51;
/// The largest AC-3 frame (1920 words at 32 kHz, `ac3tab.c`) and E-AC-3 frame (`frmsiz` is 11 bits of words: 4096 bytes).
const MAX_FRAME_BYTES: usize = 4096;
/// Bytes read for a header: the sync information and the E-AC-3 BSI fields `ac3_header::parse` reads.
const HEADER_READ: usize = 16;
/// The time base `avformat_new_stream` gives a raw stream (`avpriv_set_pts_info(st, 33, 1, 90000)` in `options.c:294`).
const TIME_BASE: (i64, i64) = (1, 90_000);
/// Samples per AC-3 audio block.
const BLOCK_SAMPLES: i64 = 256;

fn unsupported<T>(reason: &'static str) -> Result<T> {
    Err(Error::Unsupported(reason))
}

/// Reads the header of the frame at `offset`, or `None` when fewer than a full header's bytes remain or it does not
/// parse.
fn header_at(source: &mut dyn ByteSource, offset: u64) -> Result<Option<Ac3Header>> {
    let remaining = source.len().saturating_sub(offset);
    let want = usize::try_from(remaining).map_or(HEADER_READ, |r| r.min(HEADER_READ));
    if want == 0 {
        return Ok(None);
    }
    let mut bytes = [0u8; HEADER_READ];
    let bytes = bytes.get_mut(..want).unwrap_or_default();
    source.read_exact_at(offset, bytes)?;
    Ok(ac3_header::parse(bytes).ok())
}

/// Whether the file starts with [`PROBE_FRAMES`] AC-3 or E-AC-3 frames in a row, each complete and passing its CRC:
/// the reference's score 51 for `ac3`/`eac3` (`ac3dec.c:41-95`).
///
/// # Errors
///
/// [`Error::Io`] when the source fails.
pub fn is_raw_ac3(source: &mut dyn ByteSource) -> Result<bool> {
    let mut offset = 0u64;
    let mut frame = vec![0u8; MAX_FRAME_BYTES];
    for _ in 0..PROBE_FRAMES {
        let Some(header) = header_at(source, offset)? else {
            return Ok(false);
        };
        let Ok(size) = usize::try_from(header.frame_size) else {
            return Ok(false);
        };
        let Some(end) = offset.checked_add(u64::from(header.frame_size)) else {
            return Ok(false);
        };
        let Some(buffer) = frame.get_mut(..size) else {
            return Ok(false);
        };
        if end > source.len() {
            return Ok(false);
        }
        source.read_exact_at(offset, buffer)?;
        if !crate::ac3_crc::frame_crc_ok(buffer) {
            return Ok(false);
        }
        offset = end;
    }
    Ok(true)
}

/// The facts every analysed frame must share.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Shape {
    eac3: bool,
    sample_rate: u32,
    channels: u32,
    layout_mask: u32,
    bit_rate: u32,
}

impl Shape {
    fn of(header: &Ac3Header) -> Option<Self> {
        let independent = header.frame_type.is_none_or(|t| t == 0) && header.substream_id.is_none_or(|s| s == 0);
        independent.then_some(Self {
            eac3: header.bitstream_id > 10,
            sample_rate: header.sample_rate,
            channels: header.channels,
            layout_mask: header.channel_layout_mask,
            bit_rate: header.bit_rate,
        })
    }
}

/// The raw file's frames as the full parser cuts them (one packet per sync frame), for the analysis loop.
struct RawFrames<'a> {
    source: &'a mut dyn ByteSource,
    offset: u64,
    shape: Shape,
    setups: [StreamSetup; 1],
    /// Set when a frame broke the shape: the probe then falls back.
    broken: bool,
}

impl PacketSource for RawFrames<'_> {
    fn format_name(&self) -> &'static str {
        if self.shape.eac3 { "eac3" } else { "ac3" }
    }

    fn no_timestamps(&self) -> bool {
        // ff_ac3_demuxer has AVFMT_GENERIC_INDEX only.
        false
    }

    fn no_header(&self) -> bool {
        false
    }

    fn streams(&self) -> &[StreamSetup] {
        &self.setups
    }

    fn next_packet(&mut self) -> Result<Option<Packet>> {
        let len = self.source.len();
        if self.offset >= len {
            return Ok(None);
        }
        let remaining = len - self.offset;
        let Some(header) = header_at(self.source, self.offset)? else {
            // The parser hands the rest over at the end; a header that does not parse earlier means a resync.
            if remaining >= HEADER_READ as u64 {
                self.broken = true;
            }
            self.offset = len;
            return Ok(Some(self.packet(remaining, 0)));
        };
        if Shape::of(&header) != Some(self.shape) {
            self.broken = true;
        }
        let size = u64::from(header.frame_size).min(remaining);
        self.offset += size;
        let samples = i64::from(header.num_blocks) * BLOCK_SAMPLES;
        let duration = timings::rescale(samples, TIME_BASE.1, i64::from(header.sample_rate.max(1)));
        Ok(Some(self.packet(size, duration.max(0))))
    }
}

impl RawFrames<'_> {
    fn packet(&self, size: u64, duration: i64) -> Packet {
        Packet {
            stream: 0,
            size,
            dts: None,
            pts: None,
            duration,
            params_known: true,
        }
    }
}

/// Probes a raw AC-3 or E-AC-3 file that [`is_raw_ac3`] accepted.
///
/// # Errors
///
/// [`Error::Unsupported`] for the files listed in the module docs, [`Error::Io`] when the source fails.
pub fn probe(source: &mut dyn ByteSource) -> Result<ProbeResult> {
    let Some(first) = header_at(source, 0)? else {
        return unsupported("a raw AC-3 file without a first frame header");
    };
    let Some(shape) = Shape::of(&first) else {
        return unsupported("an E-AC-3 dependent or extra substream in a raw file");
    };
    let Some(layout) = first.channel_layout() else {
        return unsupported("a raw AC-3 channel layout without an ffprobe name");
    };
    let file_size = source.len();
    let mut frames = RawFrames {
        source,
        offset: 0,
        shape,
        setups: [StreamSetup {
            kind: StreamKind::Audio,
            time_base: TIME_BASE,
            full_raw: true,
            attached_pic: false,
            frame_rates_known: false,
            fps_frames: 0,
            avg_frame_rate: None,
        }],
        broken: false,
    };
    let analysis = analysis::run(&mut frames)?;
    // The parser may have read the next frame's header before handing over the last packet: it must agree too.
    if !frames.broken && frames.offset < file_size {
        if let Some(next) = header_at(frames.source, frames.offset)? {
            frames.broken = Shape::of(&next) != Some(shape);
        }
    }
    if frames.broken {
        return unsupported("a raw AC-3 file whose frames change bit rate, layout or substreams");
    }
    let Ok(size) = i64::try_from(file_size) else {
        return unsupported("a file size that does not fit");
    };
    let mut streams = [StreamTimes {
        time_base: TIME_BASE,
        start: Some(0),
        duration: None,
        bit_rate: i64::from(shape.bit_rate),
        text: false,
        video_with_packets: false,
    }];
    let (_, format_times) = timings::estimate(&mut streams, Some(size), 0);
    let (Some(duration_ts), Some(duration_us)) = (
        streams[0].duration.and_then(|d| u64::try_from(d).ok()),
        format_times.duration_us.and_then(|d| u64::try_from(d).ok()),
    ) else {
        return unsupported("a raw AC-3 file without a duration estimate");
    };
    let codec = if shape.eac3 { CodecId::Eac3 } else { CodecId::Ac3 };
    let time_base = Rational { num: 1, den: 90_000 };
    let stream = StreamInfo {
        index: 0,
        kind: StreamKind::Audio,
        codec: codec.clone(),
        profile: None,
        width: None,
        height: None,
        pix_fmt: None,
        sample_rate: Some(shape.sample_rate),
        channels: Some(shape.channels),
        channel_layout: Some(layout),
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
        bit_rate: Some(u64::from(shape.bit_rate)),
        nb_frames: None,
        tags: Vec::new(),
        tags_complete: true,
        side_data: Vec::new(),
        side_data_absent: true,
        ffprobe_extra: Some(StreamExtra {
            codec_long_name: crate::codec_long_name::long_name(&codec).unwrap_or_default(),
            mime_codec_string: if shape.eac3 { "ec-3" } else { "ac-3" }.to_owned(),
            coded_size: None,
            has_b_frames: None,
            chroma_location: None,
            sample_fmt: Some("fltp"),
            bits_per_sample: 0,
            initial_padding: 0,
            id: None,
            start_pts: 0,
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
    };
    let analysed = analysis.streams.first().map_or(0, |s| s.codec_info_duration);
    Ok(ProbeResult {
        format: FormatInfo {
            container: if shape.eac3 { Container::Eac3 } else { Container::Ac3 },
            duration: Some(TimeValue::new(duration_us, 1_000_000)),
            bit_rate: u64::try_from(format_times.bit_rate).ok(),
            probe_score: Some(PROBE_SCORE),
            start_time: Some(TimeValue::new(0, 1_000_000)),
            tags: Vec::new(),
            tags_complete: true,
            attachments_complete: true,
        },
        streams: vec![stream],
        chapters: Vec::new(),
        chapters_complete: true,
        analysis_needed: Some(AnalysisNeeded {
            bytes: analysis.read_size,
            micros: u64::try_from(timings::rescale_q(analysed, TIME_BASE, (1, 1_000_000))).unwrap_or(0),
        }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::SliceSource;

    const AC3: &[u8] = include_bytes!("../tests/fixtures/ac3/ac3_st_192k.ac3");
    const EAC3: &[u8] = include_bytes!("../tests/fixtures/ac3/eac3_st_192k.eac3");
    const DEP_71: &[u8] = include_bytes!("../tests/fixtures/ac3/eac3_synth_dep_71.eac3");

    #[test]
    fn is_raw_ac3_needs_seven_frames_from_offset_zero() {
        assert!(is_raw_ac3(&mut SliceSource::new(AC3)).expect("reads"));
        assert!(is_raw_ac3(&mut SliceSource::new(EAC3)).expect("reads"));
        let mut shifted = vec![0u8];
        shifted.extend_from_slice(AC3);
        assert!(!is_raw_ac3(&mut SliceSource::new(&shifted)).expect("reads"));
        let short = AC3.get(..AC3.len() - 1).expect("fixture");
        assert!(!is_raw_ac3(&mut SliceSource::new(short)).expect("reads"));
    }

    #[test]
    fn is_raw_ac3_refuses_a_bad_crc() {
        let mut bytes = AC3.to_vec();
        if let Some(byte) = bytes.get_mut(100) {
            *byte ^= 0x40;
        }
        assert!(!is_raw_ac3(&mut SliceSource::new(&bytes)).expect("reads"));
    }

    #[test]
    fn probe_ac3_estimates_the_duration_from_the_bit_rate() {
        let result = probe(&mut SliceSource::new(AC3)).expect("served");
        assert_eq!(result.format.container, Container::Ac3);
        let stream = result.streams.first().expect("stream");
        assert_eq!(stream.bit_rate, Some(192_000));
        // 7 frames of 768 bytes at 192 kb/s: 5376 * 8 / 192000 s = 0.224 s = 20160 ticks of 1/90000.
        assert_eq!(stream.duration.map(|d| d.ticks), Some(20_160));
        assert_eq!(result.format.bit_rate, Some(192_000));
    }

    #[test]
    fn probe_eac3_dependent_substreams_fall_back() {
        assert!(matches!(
            probe(&mut SliceSource::new(DEP_71)),
            Err(Error::Unsupported(_))
        ));
    }

    #[test]
    fn probe_changed_bit_rate_falls_back() {
        // A 192 kb/s file followed by a frame of the 5.1 640 kb/s fixture.
        let other = include_bytes!("../tests/fixtures/ac3/ac3_51_640k.ac3");
        let mut bytes = AC3.to_vec();
        bytes.extend_from_slice(other.get(..2560).expect("fixture frame"));
        assert!(matches!(
            probe(&mut SliceSource::new(&bytes)),
            Err(Error::Unsupported(_))
        ));
    }

    proptest::proptest! {
        #[test]
        fn probe_random_bytes_after_a_sync_word_never_panic(
            tail in proptest::collection::vec(proptest::num::u8::ANY, 0..4096),
        ) {
            let mut bytes = vec![0x0B, 0x77];
            bytes.extend_from_slice(&tail);
            let _ = is_raw_ac3(&mut SliceSource::new(&bytes));
            let _ = probe(&mut SliceSource::new(&bytes));
        }

        #[test]
        fn probe_a_valid_file_with_random_bytes_appended_never_panics(
            tail in proptest::collection::vec(proptest::num::u8::ANY, 0..2048),
        ) {
            let mut bytes = AC3.to_vec();
            bytes.extend_from_slice(&tail);
            let _ = probe(&mut SliceSource::new(&bytes));
        }
    }
}
