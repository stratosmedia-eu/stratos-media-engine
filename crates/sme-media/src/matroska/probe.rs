// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2003-2008 The FFmpeg Project
// Copyright (c) 2000, 2001, 2002 Fabrice Bellard
// Copyright (c) 2003 Fabrice Bellard
// Copyright (c) Stratos Contributors. Modified: assemble Matroska picture streams after track analysis, 2026-12-06.
// Derived from: jellyfin-ffmpeg/libavformat/matroskadec.c @ 7250de8375a4
// Derived from: jellyfin-ffmpeg/libavformat/demux.c @ 7250de8375a4
// Derived from: jellyfin-ffmpeg/libavformat/demux_utils.c @ 7250de8375a4
// Derived from: jellyfin-ffmpeg/libavcodec/pngdec.c @ 7250de8375a4

//! The probe of a Matroska or WebM file from its elements (RFC 9559): the `EBML` header (`DocType`), `Segment`/`Info`
//! (`TimestampScale`, `Duration`) and `Segment`/`Tracks` (one `TrackEntry` per stream). The scan reads element headers
//! only and skips `Cluster` payloads, so the cost does not depend on the length of the film. The `Info` strings and the
//! `Tags` elements (before the first cluster or named by the `SeekHead`) give the tags. Attachment streams
//! follow the tracks. A broken file is [`Malformed`]; nothing here panics on file content.

use super::attachments::{self, Attachment, PictureKind, ReadAttachments};
use super::ebml::{
    ElementHeader, children, parse_float, parse_string, parse_uint, read_header, read_header_clamped, read_payload,
};
use super::elements::id;
use super::tags::{self, ReadTags};
use crate::codec::CodecId;
use crate::frame_rate;
use crate::limits::{MAX_BOXES, MAX_INDEX_ENTRIES, MAX_METADATA_BOX_SIZE, MAX_TRACKS};
use crate::malformed::{Malformed, Result};
use crate::mp4::cover::{MAX_COVER_ART_BYTES, parse_jpeg, parse_png, stream_info_from_cover};
use crate::probe::{
    AnalysisNeeded, Chapter, Container, Disposition, FormatInfo, ProbeResult, Rational, RetainedBytes, StreamExtra,
    StreamInfo, StreamKind, TimeValue,
};
use crate::source::{ByteSource, read_loadable};
use crate::tag_list::{MAX_TAG_VALUE, TagList, c_string, timestamp_string};

const EBML: u32 = 0x1A45DFA3;
const DOC_TYPE: u32 = 0x4282;
const SEGMENT: u32 = 0x18538067;
const INFO: u32 = 0x1549A966;
const TRACKS: u32 = 0x1654AE6B;
const CLUSTER: u32 = 0x1F43B675;
const CHAPTERS: u32 = 0x1043A770;
const EDITION_ENTRY: u32 = 0x45B9;
const CHAPTER_ATOM: u32 = 0xB6;
const CHAPTER_UID: u32 = 0x73C4;
const CHAPTER_TIME_START: u32 = 0x91;
const CHAPTER_TIME_END: u32 = 0x92;
const CHAPTER_DISPLAY: u32 = 0x80;
const CHAP_STRING: u32 = 0x85;
const SEEK_HEAD: u32 = 0x114D9B74;
const SEEK: u32 = 0x4DBB;
const SEEK_ID: u32 = 0x53AB;
const SEEK_POSITION: u32 = 0x53AC;
const TITLE: u32 = 0x7BA9;
const MUXING_APP: u32 = 0x4D80;
const DATE_UTC: u32 = 0x4461;
const TRACK_ENTRY: u32 = 0xAE;
const TIMESTAMP_SCALE: u32 = 0x2AD7B1;
const DURATION: u32 = 0x4489;
const TRACK_NUMBER: u32 = 0xD7;
const TRACK_UID: u32 = 0x73C5;
const TRACK_TYPE: u32 = 0x83;
const FLAG_DEFAULT: u32 = 0x88;
const FLAG_FORCED: u32 = 0x55AA;
const FLAG_HEARING_IMPAIRED: u32 = 0x55AB;
const FLAG_VISUAL_IMPAIRED: u32 = 0x55AC;
const FLAG_ORIGINAL: u32 = 0x55AE;
const FLAG_COMMENTARY: u32 = 0x55AF;
const FLAG_LACING: u32 = 0x9C;
const DEFAULT_DURATION: u32 = 0x23E383;
const CODEC_ID: u32 = 0x86;
const CODEC_PRIVATE: u32 = 0x63A2;
const VIDEO: u32 = 0xE0;
const AUDIO: u32 = 0xE1;
const PIXEL_WIDTH: u32 = 0xB0;
const PIXEL_HEIGHT: u32 = 0xBA;

/// `TimestampScale` when the element is absent: one millisecond, in nanoseconds (RFC 9559 section 5.1.2.1).
const DEFAULT_TIMESTAMP_SCALE: u64 = 1_000_000;
/// FFmpeg refuses scales it cannot put into a 32-bit time base numerator (`matroskadec.c`).
const MAX_TIMESTAMP_SCALE: u64 = u32::MAX as u64;
/// `SamplingFrequency` when absent (RFC 9559 section 5.1.4.1.28.2).
const DEFAULT_SAMPLING_FREQUENCY: f64 = 8000.0;
/// The sample rate of an Opus stream as decoded.
const OPUS_SAMPLE_RATE: u32 = 48_000;
/// ffprobe prints `0/0` for the frame rates of a stream that is not video.
const ZERO_RATE: Rational = Rational { num: 0, den: 0 };
/// `TrackType` values that become streams (RFC 9559 section 5.1.4.1.3); other types are skipped like FFmpeg does.
const TYPE_VIDEO: u64 = 1;
const TYPE_AUDIO: u64 = 2;
const TYPE_SUBTITLE: u64 = 0x11;

const DISPLAY_UNIT: u32 = 0x54B2;
const PIXEL_CROP_BOTTOM: u32 = 0x54AA;
const PIXEL_CROP_TOP: u32 = 0x54BB;
const PIXEL_CROP_LEFT: u32 = 0x54CC;
const PIXEL_CROP_RIGHT: u32 = 0x54DD;
const STEREO_MODE: u32 = 0x53B8;
const FLAG_INTERLACED: u32 = 0x9A;
const COLOUR: u32 = 0x55B0;
const COLOUR_MATRIX: u32 = 0x55B1;
const PROJECTION: u32 = 0x7670;
const BLOCK_ADDITION_MAPPING: u32 = 0x41E4;
/// `ContentEncodings`: the track's frames are compressed (zlib, header stripping, ...) or encrypted.
const CONTENT_ENCODINGS: u32 = 0x6D80;
/// `Attachments`: top-level, lists files embedded in the segment (fonts, cover art).
const ATTACHMENTS: u32 = 0x1941_A469;
const COLOUR_RANGE: u32 = 0x55B9;
const COLOUR_TRANSFER: u32 = 0x55BA;
const COLOUR_PRIMARIES: u32 = 0x55BB;
const COLOUR_SITING_HORZ: u32 = 0x55B7;
const COLOUR_SITING_VERT: u32 = 0x55B8;

/// The video settings of a track.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoTrack {
    /// Coded width in pixels.
    pub width: u32,
    /// Coded height in pixels.
    pub height: u32,
    /// `DisplayWidth` when the file sets it.
    pub display_width: Option<u32>,
    /// `DisplayHeight` when the file sets it.
    pub display_height: Option<u32>,
    /// What the file says besides the size that ffprobe's aspect ratio, field order and colour depend on.
    pub signal: crate::video_signal::ContainerVideo,
    /// `DisplayUnit` (0 pixels, 1 centimetres, 2 inches, 3 display aspect ratio, 4 unknown).
    pub display_unit: u64,
    /// The track has something ffprobe prints as side data that is not read (a stereo mode, cropping, a projection,
    /// block additions).
    pub has_side_data: bool,
    /// The mastering display and content light side data of the `Colour` element.
    pub hdr: super::colour_hdr::ColourHdrMetadata,
}

/// The audio settings of a track.
#[derive(Debug, Clone, PartialEq)]
pub struct AudioTrack {
    /// Sampling frequency of the coded stream in Hz (default 8000).
    pub sampling_frequency: f64,
    /// Output sampling frequency in Hz when the file sets it (SBR, Opus).
    pub output_sampling_frequency: Option<f64>,
    /// Channel count (default 1).
    pub channels: u64,
    /// Bit depth when the file sets it.
    pub bit_depth: Option<u64>,
}

/// One `TrackEntry` that becomes a stream.
#[derive(Debug, Clone, PartialEq)]
pub struct MatroskaTrack {
    /// `TrackNumber`, the number blocks refer to.
    pub number: u64,
    /// `TrackUID`.
    pub uid: u64,
    /// Media type from `TrackType`.
    pub kind: StreamKind,
    /// `CodecID`, for example `V_MPEG4/ISO/AVC`.
    pub codec_id: String,
    /// `CodecPrivate` bytes (an `avcC` record, the Opus head, ...), empty when absent.
    pub codec_private: Vec<u8>,
    /// ISO 639-2 language; `eng` when the element is absent (RFC 9559 default).
    pub language: String,
    /// `FlagDefault` (default 1 when absent).
    pub is_default: bool,
    /// `FlagForced` (default 0 when absent).
    pub is_forced: bool,
    /// `FlagHearingImpaired`.
    pub is_hearing_impaired: bool,
    /// `FlagVisualImpaired`.
    pub is_visual_impaired: bool,
    /// `FlagCommentary`.
    pub is_commentary: bool,
    /// `FlagOriginal`, when present (absent and 0 are different: 0 marks a dub).
    pub original: Option<bool>,
    /// `DefaultDuration` in nanoseconds per frame.
    pub default_duration_ns: Option<u64>,
    /// `Name`, the track's title, when the file has one.
    pub name: Option<String>,
    /// `CodecDelay` in nanoseconds (Opus pre-skip), 0 when absent; block timestamps are shifted back by it.
    pub codec_delay_ns: u64,
    /// `FlagLacing` (default 1: blocks may be laced).
    pub lacing: bool,
    /// The track has `ContentEncodings`: its block data is not the codec's frames as stored (compression such as
    /// mkvmerge's header stripping, or encryption), so nothing that reads frames may use it until it is undone.
    pub content_encoded: bool,
    pub(crate) content_encodings: Option<ElementHeader>,
    /// Video settings, for a video track.
    pub video: Option<VideoTrack>,
    /// Audio settings, for an audio track.
    pub audio: Option<AudioTrack>,
}

/// What the Matroska probe found: the common probe result and the Matroska details it was made from.
#[derive(Debug, Clone, PartialEq)]
pub struct MatroskaProbe {
    /// `matroska` or `webm`.
    pub doc_type: String,
    /// Nanoseconds per timestamp tick.
    pub timestamp_scale: u64,
    /// `Duration` in timestamp ticks, when the file has one.
    pub duration_ticks: Option<f64>,
    /// The tracks that became streams, in file order (the same order as `probe.streams`).
    pub tracks: Vec<MatroskaTrack>,
    /// The attachments read from the file's `Attachments` elements, with their `FileData` byte ranges.
    pub attachments: ReadAttachments,
    /// The common probe model.
    pub probe: ProbeResult,
}

/// Probes the file and returns the common probe model.
///
/// Fails with a [`Malformed`] result for a file that does not start with an `EBML` header, a `DocType` other than
/// `matroska` and `webm`, no `Segment`, no `Tracks`, or a broken element (see [`probe_detailed`]).
pub fn probe(source: &mut dyn ByteSource) -> Result<ProbeResult> {
    Ok(probe_detailed(source)?.probe)
}

/// Probes the file and keeps the Matroska details (codec private bytes, flags, default duration).
pub fn probe_detailed(source: &mut dyn ByteSource) -> Result<MatroskaProbe> {
    let total = source.len();
    let ebml = read_header(source, 0, total)?;
    if ebml.id != EBML {
        return Err(Malformed::new(0, "file does not start with an EBML header").into());
    }
    let doc_type = read_doc_type(source, &ebml)?;
    if doc_type != "matroska" && doc_type != "webm" {
        return Err(Malformed::new(ebml.offset, "DocType is neither matroska nor webm").into());
    }
    let segment = find_segment(source, ebml.end(), total)?;
    let mut head = vec![
        0_u8;
        usize::try_from(total)
            .unwrap_or(usize::MAX)
            .min(super::probe_score::PROBE_BYTES)
    ];
    source.read_exact_at(0, &mut head)?;
    let probe_score = super::probe_score::score(&head);

    let (mut info, mut tracks_header) = (None, None);
    // `Tags` and `Chapters` are read where the scan meets them, as `matroskadec.c` parses every level-1 element before
    // the first cluster (a second `Chapters` only logs "Duplicate element"): nothing is collected per element, so a file
    // of many such elements costs time bounded by the element limit, not memory.
    let mut chapters = ChapterList {
        complete: true,
        ..ChapterList::default()
    };
    let mut read_tags = ReadTags::default();
    let mut chapters_read = false;
    let mut first_cluster: Option<u64> = None;
    let mut seek_tags: Vec<(u32, u64)> = Vec::new();
    let mut at = segment.data_offset();
    let end = segment.end();
    let mut seen = 0u64;
    // Scans the top-level elements up to the first `Cluster` (FFmpeg stops there and then follows the `SeekHead` for what it
    // has not seen) and, for a file that has `Info` or `Tracks` only after a cluster, until it has found both.
    let mut past_cluster = false;
    let mut attachment_headers: Vec<ElementHeader> = Vec::new();
    while at < end && (info.is_none() || tracks_header.is_none() || !past_cluster) {
        seen += 1;
        if seen > MAX_INDEX_ENTRIES {
            return Err(Malformed::new(at, "more elements than the limit").into());
        }
        let header = read_header_clamped(source, at, end)?;
        match header.id {
            INFO if info.is_none() => info = Some(header),
            TRACKS if tracks_header.is_none() => tracks_header = Some(header),
            ATTACHMENTS if attachment_headers.len() < MAX_TAGS_ELEMENTS => attachment_headers.push(header),
            tags::TAGS if !past_cluster => tags::read_tags(source, &header, &mut read_tags)?,
            CHAPTERS if !past_cluster => {
                read_chapters(source, &header, &mut chapters)?;
                chapters_read = true;
            }
            SEEK_HEAD if !past_cluster => {
                read_seek_head(source, &header, segment.data_offset(), &mut seek_tags)?;
            }
            // A cluster of unknown size (a live stream) swallows everything after it: nothing more to find.
            CLUSTER if header.unknown_size => {
                first_cluster.get_or_insert(header.offset);
                break;
            }
            CLUSTER => {
                first_cluster.get_or_insert(header.offset);
                past_cluster = true;
            }
            _ => {}
        }
        at = header.end();
    }
    // `Tags`, `Chapters` and `Attachments` elements the `SeekHead` points to (typically behind the clusters), as
    // `matroska_execute_seekhead` reads them: everything before the first cluster was read by the scan; each position
    // once, at most [`MAX_TAGS_ELEMENTS`]; `Chapters` only while none has been read (its level-1 entry is one per id).
    let scanned_until = first_cluster.unwrap_or(at);
    let mut seek_read: Vec<u64> = Vec::new();
    for (wanted, position) in seek_tags {
        if position < scanned_until || position >= end || seek_read.contains(&position) {
            continue;
        }
        if wanted == CHAPTERS && chapters_read {
            continue;
        }
        if seek_read.len() >= MAX_TAGS_ELEMENTS {
            break;
        }
        let header = read_header_clamped(source, position, end)?;
        if header.id != wanted {
            continue;
        }
        seek_read.push(position);
        match wanted {
            tags::TAGS => tags::read_tags(source, &header, &mut read_tags)?,
            ATTACHMENTS => attachment_headers.push(header),
            _ => {
                read_chapters(source, &header, &mut chapters)?;
                chapters_read = true;
            }
        }
    }
    let info = info.map(|h| read_info(source, &h)).transpose()?.unwrap_or_default();
    let tracks_header = tracks_header.ok_or(Malformed::new(segment.offset, "no Tracks element"))?;
    let tracks = read_tracks(source, &tracks_header)?;
    let mut read_attachments = ReadAttachments::default();
    for header in &attachment_headers {
        attachments::read_attachments(source, header, &mut read_attachments)?;
    }

    let duration_us = info
        .duration_ticks
        .and_then(|d| duration_micros(d, info.timestamp_scale));
    let duration = duration_us.map(|us| TimeValue::new(us, 1_000_000));
    let time_base = time_base(info.timestamp_scale);
    let mut streams: Vec<StreamInfo> = tracks
        .iter()
        .enumerate()
        .map(|(index, track)| stream_info(index, track, time_base, duration))
        .collect();
    // The file's tags: `Info` first (title, muxing application, date), then the `Tags` elements. Each stream's: the track
    // name first, then the tags that target the track.
    let mut format_tags = TagList::default();
    format_tags.set_opt("title", info.title.clone());
    format_tags.set_opt("encoder", info.muxing_app.clone());
    if let Some(date) = info.date_utc {
        // Nanoseconds since 2001-01-01 to microseconds since 1970 (`matroska_metadata_creation_time`).
        match (date / 1000)
            .checked_add(978_307_200_000_000)
            .and_then(timestamp_string)
        {
            Some(text) => format_tags.set("creation_time", text),
            None => format_tags.complete = false,
        }
    }
    let mut track_tags: Vec<TagList> = tracks
        .iter()
        .map(|track| {
            let mut list = TagList::default();
            list.set_opt("title", track.name.clone());
            list
        })
        .collect();
    {
        let mut targets: Vec<(u64, &mut TagList)> = tracks.iter().map(|t| t.uid).zip(track_tags.iter_mut()).collect();
        let mut chapter_targets: Vec<(u64, &mut TagList)> =
            chapters.uids.iter().copied().zip(chapters.tags.iter_mut()).collect();
        tags::apply(&read_tags, &mut format_tags, &mut targets, &mut chapter_targets);
    }
    for (stream, list) in streams.iter_mut().zip(track_tags) {
        stream.tags = list.entries;
        stream.tags_complete = list.complete;
    }
    // FFmpeg: bits per second over the container duration, truncated (`demux.c`, `estimate_timings`).
    let bit_rate = duration_us.filter(|&us| us > 0).and_then(|us| {
        let rate = total as f64 * 8.0 * 1_000_000.0 / us as f64;
        (rate >= 0.0 && rate < u64::MAX as f64).then_some(rate as u64)
    });
    let chapters_ok = chapters.complete && chapters.tags.iter().all(|t| t.complete);
    let mut chapter_list = chapters.into_chapters();
    let ends_known = Chapter::fill_ends(&mut chapter_list, duration, None);
    let mut result = MatroskaProbe {
        doc_type,
        timestamp_scale: info.timestamp_scale,
        duration_ticks: info.duration_ticks,
        tracks,
        attachments: read_attachments,
        probe: ProbeResult {
            format: FormatInfo {
                container: Container::Matroska,
                // Set after track packet analysis.
                attachments_complete: true,
                duration,
                bit_rate,
                // `matroska_probe` on the first probe buffer: 100 for a `matroska`/`webm` DocType inside the EBML
                // header's stated length, 50 otherwise (a zero-length header was answered with 100).
                probe_score,
                // Set below from the first blocks.
                start_time: None,
                tags: format_tags.entries,
                tags_complete: format_tags.complete,
            },
            streams,
            chapters_complete: ends_known && chapters_ok,
            analysis_needed: None,
            chapters: chapter_list,
        },
    };
    fill_stream_timing(source, &mut result)?;
    result.probe.format.attachments_complete = append_attachment_streams(source, &mut result, &read_tags);
    Ok(result)
}

/// Video packets FFmpeg's stream analysis reads before an H.264 stream in Matroska gets a start time, for the reorder
/// depth `max_num_reorder_frames` of its SPS. A Matroska block
/// has no decode time, and `compute_pkt_fields` fills it only once `has_decode_delay_been_guessed` holds
/// (libavformat/demux.c:759, :1150). Depth 0: the decoder must have output 7 pictures (demux.c:771), so on the 8th
/// packet. Depth 1–2: the first decoded packet sets `has_b_frames` to the depth (libavcodec/h264_slice.c:1413), so the
/// guess holds from the 2nd packet (demux.c:767), but the reorder buffer (demux.c:1146) yields a decode time only from
/// packet depth + 2. Deeper reorder (x264 writes at most 2) is not measured against the reference: `None`.
fn packets_until_start_known(reorder: u32) -> Option<usize> {
    match reorder {
        0 => Some(NO_REORDER_PACKETS),
        1 | 2 => usize::try_from(reorder + 2).ok(),
        _ => None,
    }
}

/// [`packets_until_start_known`] for depth 0 (the most it gives): `nb_decoded_frames >= 7` (demux.c:771) first holds
/// when the 8th packet is read.
const NO_REORDER_PACKETS: usize = 8;

/// Bytes of frames read to find the first packets: ffprobe's default `-probesize` is 5,000,000 (options_table.h:39) and
/// the probe serves only what comes before half of it, so reading past 4 MiB cannot change a served answer.
const FIRST_PACKETS_BYTE_CAP: u64 = 4 * 1024 * 1024;

/// The fields that come from the first blocks and the container duration: each
/// stream's start (the first block's time; audio adds its codec delay as the demuxer's `skip_samples` does), the file's
/// start (`update_stream_timings`), and the H.264 video stream's `duration`: FFmpeg gives a stream the file's duration
/// and start only when its own start is still unknown after the stream analysis (`fill_all_stream_timings`,
/// demux.c:1799), which for H.264 in Matroska means the file has fewer video packets than
/// [`packets_until_start_known`] (or the analysis stopped before them; then the stream is not served).
fn fill_stream_timing(source: &mut dyn ByteSource, result: &mut MatroskaProbe) -> Result<()> {
    let scale = result.timestamp_scale.max(1);
    let (packets, whole) = crate::remux::mkv_source::MatroskaPacketSource::first_packets(
        source,
        result,
        NO_REORDER_PACKETS,
        FIRST_PACKETS_BYTE_CAP,
    )?;
    let container_ticks = result.probe.format.duration.and_then(|d| {
        // The container duration in the file's ticks (microseconds / (scale / 1000)), rounded as the demuxer does.
        let us = u128::from(d.ticks);
        u64::try_from((us * 1000 + u128::from(scale) / 2) / u128::from(scale)).ok()
    });
    let micros = |ticks: i64| i128::from(ticks) * i128::from(scale) / 1000;
    let count = result.probe.streams.len();
    // Per stream: its start in ticks (`None`: unknown), whether it takes the container's duration and start, and
    // whether the probe can give ffprobe's answer for it at all.
    let mut starts: Vec<Option<i64>> = vec![None; count];
    let mut from_file = vec![false; count];
    let mut known = vec![true; count];
    let mut needed: Option<AnalysisNeeded> = None;
    // The file offset up to which the analysis certainly reads: the packet that decides the H.264 video's start (it
    // has to read that far), the end of the file when the video has fewer packets (it reads on to the end).
    let mut read_until = 0u64;
    // What the analysis must read to have read packet `at` (file order) of `packets`.
    let need_at = |at: usize| -> Option<AnalysisNeeded> {
        let read = packets.get(..=at)?;
        // `read_size` counts the packets before the one read (demux.c:2788 checks it before each read).
        let bytes = read
            .iter()
            .take(at)
            .map(|p| u64::from(p.data.size))
            .fold(0u64, u64::saturating_add);
        // The analysed duration of any stream is at most the span of the times read plus one packet.
        let times = read.iter().map(|p| p.pts.unwrap_or(p.dts));
        let span = times.clone().max()?.saturating_sub(times.min()?);
        let longest = read.iter().map(|p| i64::from(p.duration)).max().unwrap_or(0);
        let micros = u64::try_from(micros(span.saturating_add(longest))).ok()?;
        Some(AnalysisNeeded { bytes, micros })
    };
    for (index, (stream, track)) in result.probe.streams.iter().zip(&result.tracks).enumerate() {
        let first = packets
            .iter()
            .find(|p| p.stream == index)
            .map(|p| p.pts.unwrap_or(p.dts));
        // `skip_samples` for audio: the codec delay in ticks, added back to the first time.
        let delay = if track.kind == StreamKind::Audio {
            i64::try_from((u128::from(track.codec_delay_ns) * 2 + u128::from(scale)) / (u128::from(scale) * 2)).ok()
        } else {
            Some(0)
        };
        let start = first.zip(delay).and_then(|(t, d)| t.checked_add(d));
        if !(matches!(stream.codec, CodecId::H264 | CodecId::Hevc) && stream.kind == StreamKind::Video) {
            if let Some(slot) = starts.get_mut(index) {
                *slot = start;
            }
            continue;
        }
        let reorder = if stream.codec == CodecId::Hevc {
            crate::hevc_sps::sps_of_hvcc(&stream.codec_private)
                .ok()
                .flatten()
                .map(|sps| sps.num_reorder_pics)
        } else {
            crate::h264_sps::sps_of_avcc(&stream.codec_private)
                .ok()
                .flatten()
                .and_then(|sps| sps.vui)
                .and_then(|vui| vui.num_reorder_frames)
        };
        let Some(wanted) = reorder.and_then(packets_until_start_known) else {
            if let Some(slot) = known.get_mut(index) {
                *slot = false;
            }
            continue;
        };
        let mut own = packets
            .iter()
            .enumerate()
            .filter(|(_, p)| p.stream == index)
            .map(|(at, _)| at);
        let (decisive, last) = (own.clone().nth(wanted - 1), own.next_back());
        let reach = match (decisive, last) {
            // The analysis reads this packet (when the command's limits allow it): the start is the stream's own.
            (Some(at), _) => {
                if let Some(slot) = starts.get_mut(index) {
                    *slot = start;
                }
                read_until = read_until.max(packets.get(at).map_or(0, |p| p.data.offset));
                need_at(at)
            }
            // Fewer packets in the whole file: the start stays unknown however far the analysis reads. It still has
            // to decode them for the codec fields (profile, level, pixel format), so it must read up to the last one.
            (None, Some(at)) if whole => {
                if let Some(slot) = from_file.get_mut(index) {
                    *slot = true;
                }
                read_until = u64::MAX;
                need_at(at)
            }
            // No packet, or not read far enough to tell.
            _ => None,
        };
        match reach {
            Some(here) => needed = Some(needed.map_or(here, |n| n.union(here))),
            None => {
                if let Some(slot) = known.get_mut(index) {
                    *slot = false;
                }
            }
        }
    }
    // A subtitle track is sparse: ffprobe sees its first packet only when the analysis reads that far. Past what it
    // certainly reads, the stream may still have no start of its own and take the file's start and duration instead
    // (measured on a 60 s file with a subtitle at 3 s: SubRip start 0 and the file's duration, PGS without a size), which
    // the packets cannot tell: such a stream is left to ffprobe.
    for (index, stream) in result.probe.streams.iter().enumerate() {
        let first = packets.iter().find(|p| p.stream == index);
        if stream.kind == StreamKind::Subtitle && first.is_some_and(|p| p.data.offset > read_until) {
            if let Some(slot) = known.get_mut(index) {
                *slot = false;
            }
        }
    }
    // The file's start (`update_stream_timings`, demux.c:1705): the earliest start of the streams that have one, a
    // subtitle's only when no other stream has one or it is less than a second earlier (demux.c:1757).
    let earliest = |text: bool| {
        result
            .probe
            .streams
            .iter()
            .zip(&starts)
            .filter(|(s, _)| (s.kind == StreamKind::Subtitle) == text)
            .filter_map(|(_, start)| *start)
            .min()
    };
    let file_start = match (earliest(false), earliest(true)) {
        (None, text) => text,
        (Some(main), Some(text)) if main > text && micros(main.saturating_sub(text)) < 1_000_000 => Some(text),
        (main, _) => main,
    };
    // Opus audio is answered next to H.264 video only: beside VP9 (WebM) ffprobe's start of the audio differs from what the
    // packets give (`vp9_opus.webm`: 32 ms against 0), not understood yet.
    let h264_video_only = result
        .probe
        .streams
        .iter()
        .all(|s| s.kind != StreamKind::Video || s.codec == CodecId::H264);
    // AC-3 and E-AC-3: the decoder's channels, rate and bit rate come from the sync headers of the packets read while probing.
    let ac3: Vec<Option<crate::ac3_header::Ac3Header>> = (0..count)
        .map(|index| ac3_stream_header(source, &packets, index, &result.probe.streams))
        .collect();
    let nal_ok: Vec<bool> = (0..count)
        .map(|index| first_video_packet_splits(source, &packets, index, &result.probe.streams))
        .collect();
    let dts: Vec<Option<crate::dts_header::DtsHeader>> = (0..count)
        .map(|index| dts_stream_header(source, &packets, index, &result.probe.streams))
        .collect();
    let truehd: Vec<Option<crate::mlp_header::MlpHeader>> = (0..count)
        .map(|index| truehd_stream_header(source, &packets, index, &result.probe.streams))
        .collect();
    let mp3: Vec<Option<crate::mpeg_audio_header::MpegAudioHeader>> = (0..count)
        .map(|index| mp3_stream_header(source, &packets, index, &result.probe.streams))
        .collect();
    let vorbis: Vec<Option<crate::vorbis_header::VorbisHeader>> =
        result.probe.streams.iter().map(vorbis_stream_header).collect();
    let av1: Vec<Option<crate::av1_config::Av1Config>> = result
        .probe
        .streams
        .iter()
        .map(|s| {
            if s.codec == CodecId::Av1 {
                crate::av1_config::parse_av1_config_record(&s.codec_private).ok()
            } else {
                None
            }
        })
        .collect();
    let bitmap: Vec<Option<(u32, u32)>> = result
        .probe
        .streams
        .iter()
        .enumerate()
        .map(|(index, stream)| match stream.codec {
            CodecId::HdmvPgs => pgs_stream_size(source, &packets, index, read_until),
            CodecId::DvdSubtitle => crate::subtitles::bitmap::vobsub_canvas(&stream.codec_private).flatten(),
            _ => None,
        })
        .collect();
    for (index, (stream, track)) in result.probe.streams.iter_mut().zip(&result.tracks).enumerate() {
        if let Some((width, height)) = bitmap.get(index).copied().flatten() {
            stream.width = Some(width);
            stream.height = Some(height);
        }
        let takes_file = from_file.get(index).copied().unwrap_or(false);
        // A stream without a start of its own gets the file's (`fill_all_stream_timings`, demux.c:1805).
        let start = if takes_file {
            file_start
        } else {
            starts.get(index).copied().flatten()
        };
        if takes_file {
            stream.duration = result.probe.format.duration;
        }
        // A negative start (a block before time zero) and a start nobody knows are not reproduced: the stream stays
        // with ffprobe.
        if let (true, Some(start_pts)) = (
            known.get(index).copied().unwrap_or(false),
            start.and_then(|s| u64::try_from(s).ok()),
        ) {
            let duration_ticks = takes_file.then_some(container_ticks).flatten();
            stream.ffprobe_extra = matroska_extra(stream, track, start_pts, duration_ticks, takes_file)
                .filter(|_| stream.codec != CodecId::Opus || h264_video_only)
                // Frames stored compressed or stripped: what the packets give is not what ffprobe reads.
                .filter(|_| !track.content_encoded)
                // AC-3/E-AC-3 only with agreeing sync headers: the bit rate below comes from them.
                .filter(|_| {
                    !matches!(stream.codec, CodecId::Ac3 | CodecId::Eac3) || ac3.get(index).is_some_and(Option::is_some)
                })
                // H.264/HEVC only when the first packet splits into NAL units (a truncated first block is
                // not decoded, and ffprobe then prints none of the decoder's fields).
                .filter(|_| {
                    !matches!(stream.codec, CodecId::H264 | CodecId::Hevc)
                        || nal_ok.get(index).copied().unwrap_or(false)
                })
                // DTS only with agreeing core headers:
                .filter(|_| stream.codec != CodecId::Dts || dts.get(index).is_some_and(Option::is_some))
                // TrueHD only with a validated major sync in the first block:
                .filter(|_| stream.codec != CodecId::TrueHd || truehd.get(index).is_some_and(Option::is_some))
                // MP3 only with agreeing frame headers:
                .filter(|_| stream.codec != CodecId::Mp3 || mp3.get(index).is_some_and(Option::is_some))
                // Vorbis only with agreeing identification header in CodecPrivate:
                .filter(|_| stream.codec != CodecId::Vorbis || vorbis.get(index).is_some_and(Option::is_some))
                // AV1 only with agreeing av1C in CodecPrivate:
                .filter(|_| stream.codec != CodecId::Av1 || av1.get(index).is_some_and(Option::is_some));
        }
        if let Some(header) = ac3.get(index).and_then(Option::as_ref)
            && stream.ffprobe_extra.is_some()
        {
            stream.bit_rate = Some(u64::from(header.bit_rate));
        }
        if let Some(header) = dts.get(index).and_then(Option::as_ref)
            && stream.ffprobe_extra.is_some()
        {
            if let Some(bit_rate) = header.bit_rate {
                stream.bit_rate = Some(u64::from(bit_rate));
            }
            stream.profile = Some("DTS".to_owned());
            stream.channel_layout = header.core_layout();
        }
        if let Some(header) = truehd.get(index).and_then(Option::as_ref)
            && stream.ffprobe_extra.is_some()
        {
            // FFmpeg's TrueHD decoder outputs 24-bit samples in s32 whatever the source depth (16- and 24-bit
            // encodes measured, 2026-10-26).
            stream.bits_per_raw_sample = Some(24);
            stream.channel_layout = header.ffprobe_layout();
        }
        if let Some(header) = mp3.get(index).and_then(Option::as_ref)
            && stream.ffprobe_extra.is_some()
        {
            if let Some(bit_rate) = header.bit_rate {
                stream.bit_rate = Some(u64::from(bit_rate));
            }
        }
        if stream.ffprobe_extra.is_some() {
            match stream.codec {
                CodecId::Flac => {
                    // Without a channel mask (STREAMINFO alone) the decoder names the FLAC specification's layouts, not the
                    // default for the count (measured on the reference, on a grid of codecs and layouts).
                    stream.channel_layout = match stream.channels {
                        Some(1) => Some("mono"),
                        Some(2) => Some("stereo"),
                        Some(3) => Some("3.0"),
                        Some(4) => Some("quad"),
                        Some(5) => Some("5.0(side)"),
                        Some(6) => Some("5.1(side)"),
                        Some(7) => Some("6.1"),
                        Some(8) => Some("7.1"),
                        _ => None,
                    };
                    stream.bits_per_raw_sample =
                        flac_stream_info(&track.codec_private).map(|f| u32::from(f.bits_per_sample));
                }
                CodecId::PcmS16le | CodecId::PcmS16be => {
                    stream.channel_layout = None;
                    stream.bit_rate = stream
                        .sample_rate
                        .zip(stream.channels)
                        .map(|(rate, channels)| u64::from(rate) * u64::from(channels) * 16);
                }
                _ => {}
            }
        }
        if stream.kind == StreamKind::Subtitle && stream.ffprobe_extra.is_some() {
            stream.duration = None;
        }
        stream.side_data_absent = match track.kind {
            StreamKind::Video => track.video.as_ref().is_some_and(|v| !v.has_side_data),
            _ => true,
        };
        if let (StreamKind::Video, Some(video)) = (track.kind, track.video.as_ref()) {
            // `mkv_parse_video_color` adds the content light level before the mastering display metadata.
            if let Some(light) = video.hdr.content_light_level {
                stream.side_data.push(crate::probe::SideData::ContentLightLevel(
                    crate::probe::ContentLightLevelMetadata {
                        max_content: u64::from(light.max_content),
                        max_average: u64::from(light.max_average),
                    },
                ));
            }
            if let Some(mastering) = video.hdr.mastering_display {
                stream
                    .side_data
                    .push(crate::probe::SideData::MasteringDisplayRatios(mastering));
            }
            // A chroma siting in the container wins over the decoder's location.
            if let (Some(extra), Some(location)) = (stream.ffprobe_extra.as_mut(), video.signal.chroma_location) {
                extra.chroma_location = Some(location);
            }
        }
    }
    if let Some(earliest) = file_start
        && earliest >= 0
    {
        result.probe.format.start_time = u64::try_from(micros(earliest))
            .ok()
            .map(|us| TimeValue::new(us, 1_000_000));
    }
    result.probe.analysis_needed = needed;
    Ok(())
}

/// ffprobe's remaining stream fields for a supported stream of a Matroska file (see the MP4 model in
/// `mp4/probe.rs`); `None` for every other stream.
///
/// `video_has_duration` indicates whether the stream inherits its duration and start time from the container
/// (`takes_file`) because too few packets were read to establish an independent stream start PTS.
/// For video, this sets `duration_ts` from `video_duration_ticks`. For audio streams like Opus, inheriting file
/// duration means the stream start was not verified from its own packets, and full demuxer analysis could yield
/// a different start time; such streams fall back to ffprobe (`None`).
fn matroska_extra(
    info: &StreamInfo,
    track: &MatroskaTrack,
    start_pts: u64,
    video_duration_ticks: Option<u64>,
    video_has_duration: bool,
) -> Option<StreamExtra> {
    use crate::codec_long_name::long_name;
    let codec_long_name = long_name(&info.codec)?;
    let extradata_size = info.codec_private.len();
    match (&info.codec, info.kind) {
        (CodecId::H264, StreamKind::Video) if info.video_signal_known => {
            let record = &info.codec_private;
            let sps = crate::h264_sps::sps_of_avcc(record).ok().flatten()?;
            let vui = sps.vui?;
            let mime = format!(
                "avc1.{:02x}{:02x}{:02x}",
                record.get(1)?,
                record.get(2)?,
                record.get(3)?
            );
            Some(StreamExtra {
                codec_long_name,
                mime_codec_string: mime,
                coded_size: Some((info.width?, info.height?)),
                has_b_frames: Some(vui.num_reorder_frames?),
                chroma_location: Some(
                    [
                        "unspecified",
                        "left",
                        "center",
                        "topleft",
                        "top",
                        "bottomleft",
                        "bottom",
                    ]
                    .get(usize::from(vui.chroma_location))
                    .copied()?,
                )
                // ffprobe leaves an unspecified location out (`print_str_opt`), as for HEVC.
                .filter(|&name| name != "unspecified"),
                sample_fmt: None,
                bits_per_sample: 0,
                initial_padding: 0,
                id: None,
                start_pts,
                duration_ts: if video_has_duration {
                    Some(video_duration_ticks?)
                } else {
                    None
                },
                extradata_size,
                audio_service_type: None,
            })
        }
        (CodecId::Hevc, StreamKind::Video) if info.video_signal_known => {
            let sps = crate::hevc_sps::sps_of_hvcc(&info.codec_private).ok().flatten()?;
            // Only 4:2:0 has a chroma location (`export_stream_params`): `left` unless the VUI states one.
            let chroma_location = (sps.chroma_format_idc == 1).then(|| {
                let code = sps.vui.map_or(1, |v| v.common.chroma_location);
                [
                    "unspecified",
                    "left",
                    "center",
                    "topleft",
                    "top",
                    "bottomleft",
                    "bottom",
                ]
                .get(usize::from(code))
                .copied()
            });
            Some(StreamExtra {
                codec_long_name,
                mime_codec_string: String::new(),
                coded_size: Some((sps.width, sps.height)),
                has_b_frames: Some(sps.num_reorder_pics),
                chroma_location: chroma_location.flatten().filter(|&n| n != "unspecified"),
                sample_fmt: None,
                bits_per_sample: 0,
                initial_padding: 0,
                id: None,
                start_pts,
                duration_ts: if video_has_duration {
                    Some(video_duration_ticks?)
                } else {
                    None
                },
                extradata_size,
                audio_service_type: None,
            })
        }
        (CodecId::Av1, StreamKind::Video) if info.video_signal_known => {
            // `ff_make_codec_str` (libavformat/codecstring.c): the sequence header's fields, the colour part only when
            // the header describes colours.
            let seq = crate::av1_config::parse_av1_config_record(&info.codec_private)
                .ok()?
                .sequence?;
            let mut mime = format!(
                "av01.{}.{:02}{}.{:02}",
                seq.profile,
                seq.level,
                if seq.tier != 0 { "H" } else { "M" },
                seq.bit_depth,
            );
            if seq.color_description_present {
                mime.push_str(&format!(
                    ".{}.{}{}{}.{:02}.{:02}.{:02}.{}",
                    u8::from(seq.monochrome),
                    u8::from(seq.chroma_subsampling_x),
                    u8::from(seq.chroma_subsampling_y),
                    seq.chroma_sample_position,
                    seq.color_primaries,
                    seq.transfer_characteristics,
                    seq.matrix_coefficients,
                    seq.color_range,
                ));
            }
            Some(StreamExtra {
                codec_long_name,
                mime_codec_string: mime,
                coded_size: Some((info.width?, info.height?)),
                has_b_frames: Some(0),
                chroma_location: None,
                sample_fmt: None,
                bits_per_sample: 0,
                initial_padding: 0,
                id: None,
                start_pts,
                duration_ts: if video_has_duration {
                    Some(video_duration_ticks?)
                } else {
                    None
                },
                extradata_size,
                audio_service_type: None,
            })
        }
        (CodecId::Aac, StreamKind::Audio) => {
            // AAC-LC only: the decoder fixes the object type of an SBR or PS stream while probing.
            let first = u16::from_be_bytes([*info.codec_private.first()?, *info.codec_private.get(1)?]);
            (first >> 11 == 2).then_some(())?;
            // A program config element (channel configuration 0) names the layout in the bitstream: left to ffprobe.
            crate::mpeg4audio::ffprobe_layout(&info.codec_private)?;
            let rate = u128::from(info.sample_rate?);
            // `initial_padding` is the codec delay in samples, rounded to nearest.
            let padding = (u128::from(track.codec_delay_ns) * rate + 500_000_000) / 1_000_000_000;
            Some(StreamExtra {
                codec_long_name,
                mime_codec_string: "mp4a.40.2".to_owned(),
                coded_size: None,
                has_b_frames: None,
                chroma_location: None,
                sample_fmt: Some("fltp"),
                bits_per_sample: 0,
                initial_padding: u32::try_from(padding).ok()?,
                id: None,
                start_pts,
                duration_ts: None,
                extradata_size,
                audio_service_type: None,
            })
        }
        // AC-3 and E-AC-3: the stream is answered only when its packets' sync headers agree with the track (see
        // `ac3_stream_header`); `initial_padding` is 256 for both, as measured on the reference (the decoder's delay).
        (CodecId::Ac3 | CodecId::Eac3, StreamKind::Audio) if info.bit_rate.is_none() && !video_has_duration => {
            Some(StreamExtra {
                codec_long_name,
                mime_codec_string: if info.codec == CodecId::Ac3 { "ac-3" } else { "ec-3" }.to_owned(),
                coded_size: None,
                has_b_frames: None,
                chroma_location: None,
                sample_fmt: Some("fltp"),
                bits_per_sample: 0,
                initial_padding: 256,
                id: None,
                start_pts,
                duration_ts: None,
                extradata_size,
                audio_service_type: None,
            })
        }
        // FLAC: `CodecPrivate` is `fLaC` and one STREAMINFO block (FFmpeg's extradata is the 34 bytes), agreeing with
        // the track; 16 and 24 bits (`s16`, `s32`), as measured on the reference decoder.
        (CodecId::Flac, StreamKind::Audio) if info.bit_rate.is_none() && !video_has_duration => {
            let flac = flac_stream_info(&info.codec_private)?;
            if Some(flac.sample_rate) != info.sample_rate || Some(u32::from(flac.channels)) != info.channels {
                return None;
            }
            Some(StreamExtra {
                codec_long_name,
                mime_codec_string: "flac".to_owned(),
                coded_size: None,
                has_b_frames: None,
                chroma_location: None,
                sample_fmt: Some(if flac.bits_per_sample == 16 { "s16" } else { "s32" }),
                bits_per_sample: 0,
                initial_padding: 0,
                id: None,
                start_pts,
                duration_ts: None,
                extradata_size: 34,
                audio_service_type: None,
            })
        }
        // 16-bit PCM: the bit rate is the rate times the channels times 16, no layout is printed (the
        // demuxer leaves the order unspecified).
        (CodecId::PcmS16le | CodecId::PcmS16be, StreamKind::Audio)
            if info.bit_rate.is_none() && !video_has_duration =>
        {
            Some(StreamExtra {
                codec_long_name,
                mime_codec_string: String::new(),
                coded_size: None,
                has_b_frames: None,
                chroma_location: None,
                sample_fmt: Some("s16"),
                bits_per_sample: 16,
                initial_padding: 0,
                id: None,
                start_pts,
                duration_ts: None,
                extradata_size: 0,
                audio_service_type: None,
            })
        }
        // DTS: the stream is answered only when its packets' core headers agree with the track (see
        // `dts_stream_header`); `initial_padding` is 0 and `sample_fmt` is "fltp", as measured on the reference.
        (CodecId::Dts, StreamKind::Audio) if info.bit_rate.is_none() && !video_has_duration => Some(StreamExtra {
            codec_long_name,
            mime_codec_string: String::new(),
            coded_size: None,
            has_b_frames: None,
            chroma_location: None,
            sample_fmt: Some("fltp"),
            bits_per_sample: 0,
            initial_padding: 0,
            id: None,
            start_pts,
            duration_ts: None,
            extradata_size,
            audio_service_type: None,
        }),
        // TrueHD: the stream is answered only when its first block contains a major sync (see
        // `truehd_stream_header`); `initial_padding` is 0 and `sample_fmt` is "s32", as measured on the reference.
        (CodecId::TrueHd, StreamKind::Audio) if info.bit_rate.is_none() && !video_has_duration => Some(StreamExtra {
            codec_long_name,
            mime_codec_string: String::new(),
            coded_size: None,
            has_b_frames: None,
            chroma_location: None,
            sample_fmt: Some("s32"),
            bits_per_sample: 0,
            initial_padding: 0,
            id: None,
            start_pts,
            duration_ts: None,
            extradata_size,
            audio_service_type: None,
        }),
        // MP3: the stream is answered only when its packets' MPEG audio headers agree with the track (see
        // `mp3_stream_header`); `initial_padding` is the codec delay in samples (as in `matroskadec.c`), `sample_fmt` is
        // "fltp", `bits_per_sample` is 0, and `mime_codec_string` is "mp4a.40.34", as measured on the reference.
        (CodecId::Mp3, StreamKind::Audio) if info.bit_rate.is_none() && !video_has_duration => {
            let rate = u128::from(info.sample_rate?);
            let padding = (u128::from(track.codec_delay_ns) * rate + 500_000_000) / 1_000_000_000;
            Some(StreamExtra {
                codec_long_name,
                mime_codec_string: "mp4a.40.34".to_owned(),
                coded_size: None,
                has_b_frames: None,
                chroma_location: None,
                sample_fmt: Some("fltp"),
                bits_per_sample: 0,
                initial_padding: u32::try_from(padding).ok()?,
                id: None,
                start_pts,
                duration_ts: None,
                extradata_size,
                audio_service_type: None,
            })
        }
        // Vorbis: the stream is answered only when its CodecPrivate Xiph-laced identification header agrees with
        // the track (see `vorbis_stream_header`); `initial_padding` is the codec delay in samples (as in `matroskadec.c`),
        // `sample_fmt` is "fltp", `bits_per_sample` is 0, and `mime_codec_string` is "vorbis", as measured on the reference.
        (CodecId::Vorbis, StreamKind::Audio) if info.bit_rate.is_none() && !video_has_duration => {
            let rate = u128::from(info.sample_rate?);
            let padding = (u128::from(track.codec_delay_ns) * rate + 500_000_000) / 1_000_000_000;
            Some(StreamExtra {
                codec_long_name,
                mime_codec_string: "vorbis".to_owned(),
                coded_size: None,
                has_b_frames: None,
                chroma_location: None,
                sample_fmt: Some("fltp"),
                bits_per_sample: 0,
                initial_padding: u32::try_from(padding).ok()?,
                id: None,
                start_pts,
                duration_ts: None,
                extradata_size,
                audio_service_type: None,
            })
        }
        (CodecId::Opus, StreamKind::Audio) => {
            // `CodecDelay` (the pre-skip) is the decoder's initial padding; a track without it is left to ffprobe.
            //
            // The `video_has_duration` rule:
            // When `video_has_duration` is true, the track did not read enough packets to learn its own
            // start timestamp and was assigned the container file's start and duration (`takes_file`).
            // FFmpeg's full demuxer analysis can discover an audio start that differs from the container's
            // (e.g. `vp9_opus.webm`, where packets show the audio start at 32 ms, but the file start is 0).
            // To ensure byte-identical parity with ffprobe, Opus tracks taking file timing (`video_has_duration`)
            // fall back to ffprobe (`None`). When `!video_has_duration`, the stream has a verified start from its
            // own packets, allowing `StreamExtra` to be served.
            (track.codec_delay_ns > 0 && !video_has_duration).then_some(())?;
            let head = crate::opus_head::parse(
                Some(&info.codec_private),
                info.channels.and_then(|c| u8::try_from(c).ok()).unwrap_or(2),
            )
            .ok()?;
            matches!(head.mapping_family, 0..=2).then_some(())?;
            // Delay in nanoseconds converted to samples at 48 kHz, rounding to the nearest sample:
            // `(codec_delay_ns * 48_000 + 500_000_000) / 1_000_000_000`. Tested on non-whole-sample
            // delay with `h264_opus_delay651.mkv` (6.51 ms = 312.48 samples -> 312).
            let padding = (u128::from(track.codec_delay_ns) * 48_000 + 500_000_000) / 1_000_000_000;
            Some(StreamExtra {
                codec_long_name,
                mime_codec_string: "opus".to_owned(),
                coded_size: None,
                has_b_frames: None,
                chroma_location: None,
                sample_fmt: Some(crate::opus_head::SAMPLE_FMT),
                bits_per_sample: 0,
                initial_padding: u32::try_from(padding).ok()?,
                id: None,
                start_pts,
                duration_ts: None,
                extradata_size,
                audio_service_type: None,
            })
        }
        // SubRip text: ffprobe prints no mime string, no extradata size and no duration for it (measured on `mkv_multi.mkv`
        // and a 14 s file with an `srt` track).
        (CodecId::Subrip, StreamKind::Subtitle) => Some(StreamExtra {
            codec_long_name,
            mime_codec_string: String::new(),
            coded_size: None,
            has_b_frames: None,
            chroma_location: None,
            sample_fmt: None,
            bits_per_sample: 0,
            initial_padding: 0,
            id: None,
            start_pts,
            duration_ts: None,
            extradata_size: 0,
            audio_service_type: None,
        }),
        // ASS and SSA text: the decoder keeps the script header as extradata; a track without one is left to ffprobe
        // (measured on `mkv_pgs_ass_font.mkv`: no mime string, no duration).
        (CodecId::Ass, StreamKind::Subtitle) if extradata_size > 0 => Some(StreamExtra {
            codec_long_name,
            mime_codec_string: String::new(),
            coded_size: None,
            has_b_frames: None,
            chroma_location: None,
            sample_fmt: None,
            bits_per_sample: 0,
            initial_padding: 0,
            id: None,
            start_pts,
            duration_ts: None,
            extradata_size,
            audio_service_type: None,
        }),
        // PGS bitmaps: the decoder reports the video size of the presentation segments (`width` and `height` of the
        // stream, set from the packets by `fill_stream_timing`); without them the stream is left to ffprobe.
        (codec, StreamKind::Subtitle)
            if match codec {
                CodecId::HdmvPgs => info.width.is_some() && info.height.is_some() && extradata_size == 0,
                CodecId::DvdSubtitle => crate::subtitles::bitmap::vobsub_canvas(&track.codec_private).is_some(),
                CodecId::DvbSubtitle => matches!(extradata_size, 0 | 4 | 5),
                _ => false,
            } =>
        {
            Some(StreamExtra {
                codec_long_name,
                mime_codec_string: String::new(),
                coded_size: None,
                has_b_frames: None,
                chroma_location: None,
                sample_fmt: None,
                bits_per_sample: 0,
                initial_padding: 0,
                id: None,
                start_pts,
                duration_ts: None,
                extradata_size,
                audio_service_type: None,
            })
        }
        _ => None,
    }
}

/// PGS dimensions come from a presentation segment that the analysis reads before it stops.
fn pgs_stream_size(
    source: &mut dyn ByteSource,
    packets: &[crate::remux::session::Packet],
    index: usize,
    read_until: u64,
) -> Option<(u32, u32)> {
    use crate::subtitles::bitmap::{MAX_BITMAP_PACKET_BYTES, pgs_canvas};
    let mut size = None;
    for packet in packets.iter().filter(|p| p.stream == index) {
        let bytes = u64::from(packet.data.size);
        if bytes > MAX_BITMAP_PACKET_BYTES {
            return None;
        }
        let data = read_loadable(source, packet.data.offset, bytes).ok()?;
        if let Some(dimensions) = pgs_canvas(&data)? {
            if size.is_some_and(|previous| previous != dimensions) {
                return None;
            }
            if packet.data.offset <= read_until {
                size = Some(dimensions);
            }
        }
    }
    size
}

fn read_doc_type(source: &mut dyn ByteSource, ebml: &ElementHeader) -> Result<String> {
    for child in children(source, ebml)? {
        if child.id == DOC_TYPE {
            let data = read_payload(source, &child)?;
            return Ok(parse_string(&data, child.data_offset())?.to_owned());
        }
    }
    // RFC 8794: the default DocType is `matroska`.
    Ok("matroska".to_owned())
}

/// The first `Segment` after the `EBML` header (other top-level elements such as `Void` are skipped). A `Segment` that
/// claims more than the file holds is cut to the file (an unfinished download still has its headers up front).
fn find_segment(source: &mut dyn ByteSource, mut at: u64, total: u64) -> Result<ElementHeader> {
    let mut seen = 0u64;
    while at < total {
        seen += 1;
        if seen > MAX_INDEX_ENTRIES {
            return Err(Malformed::new(at, "more elements than the limit").into());
        }
        let header = read_header_clamped(source, at, total)?;
        if header.id == SEGMENT {
            return Ok(header);
        }
        at = header.end();
    }
    Err(Malformed::new(total, "no Segment element").into())
}

struct Info {
    timestamp_scale: u64,
    duration_ticks: Option<f64>,
    title: Option<String>,
    muxing_app: Option<String>,
    /// `DateUTC` in nanoseconds since 2001-01-01, when the element has its 8 bytes.
    date_utc: Option<i64>,
}

impl Default for Info {
    fn default() -> Self {
        Self {
            timestamp_scale: DEFAULT_TIMESTAMP_SCALE,
            duration_ticks: None,
            title: None,
            muxing_app: None,
            date_utc: None,
        }
    }
}

/// The most `Tags`, `Chapters` and `Attachments` elements read from what a `SeekHead` names, and the most `Attachments`
/// kept from the scan (`Tags` and `Chapters` before the first cluster are all read where the scan meets them, as FFmpeg
/// does).
const MAX_TAGS_ELEMENTS: usize = 64;

/// The positions (as file offsets) the `SeekHead` gives for `Tags` and `Chapters` elements, with the element's ID.
fn read_seek_head(
    source: &mut dyn ByteSource,
    header: &ElementHeader,
    segment_data: u64,
    positions: &mut Vec<(u32, u64)>,
) -> Result<()> {
    for entry in children(source, header)? {
        if entry.id != SEEK {
            continue;
        }
        let (mut wanted, mut position) = (None, None);
        for part in children(source, &entry)? {
            match part.id {
                SEEK_ID => {
                    wanted = match read_payload(source, &part)?.as_slice() {
                        [0x12, 0x54, 0xC3, 0x67] => Some(tags::TAGS),
                        [0x10, 0x43, 0xA7, 0x70] => Some(CHAPTERS),
                        [0x19, 0x41, 0xA4, 0x69] => Some(ATTACHMENTS),
                        _ => None,
                    }
                }
                SEEK_POSITION => position = Some(uint(source, &part)?),
                _ => {}
            }
        }
        if let (Some(wanted), Some(position)) = (wanted, position) {
            if let Some(at) = segment_data.checked_add(position) {
                if positions.len() < MAX_TAGS_ELEMENTS {
                    positions.push((wanted, at));
                }
            }
        }
    }
    Ok(())
}

/// The chapters FFmpeg lists (`matroska_read_header`), with the tags a `Tags` element may add to them.
#[derive(Default)]
struct ChapterList {
    chapters: Vec<Chapter>,
    uids: Vec<u64>,
    tags: Vec<TagList>,
    /// Starts of the chapters: the largest so far (FFmpeg only lists a chapter that starts after it).
    max_start: u64,
    complete: bool,
}

impl ChapterList {
    fn into_chapters(mut self) -> Vec<Chapter> {
        for (chapter, tags) in self.chapters.iter_mut().zip(self.tags) {
            chapter.tags = tags.entries;
        }
        self.chapters
    }
}

/// The most chapters read from a file. Real files have dozens; a hostile one could have a million atoms.
const MAX_CHAPTERS: usize = 10_000;

/// Reads a `Chapters` element: the `ChapterAtom`s of every `EditionEntry` (nested atoms are not read, as FFmpeg does not).
fn read_chapters(source: &mut dyn ByteSource, header: &ElementHeader, list: &mut ChapterList) -> Result<()> {
    for edition in children(source, header)? {
        if edition.id != EDITION_ENTRY {
            continue;
        }
        for atom in children(source, &edition)? {
            if atom.id != CHAPTER_ATOM {
                continue;
            }
            let (mut uid, mut start, mut end, mut title) = (0u64, None, None, None);
            for part in children(source, &atom)? {
                match part.id {
                    CHAPTER_UID => uid = uint(source, &part)?,
                    CHAPTER_TIME_START => start = Some(uint(source, &part)?),
                    CHAPTER_TIME_END => end = Some(uint(source, &part)?),
                    CHAPTER_DISPLAY => {
                        for display in children(source, &part)? {
                            if display.id == CHAP_STRING {
                                title = tag_text(source, &display)?;
                            }
                        }
                    }
                    _ => {}
                }
            }
            let Some(start) = start else { continue };
            // FFmpeg lists a chapter that has a UID and starts after the largest start so far (or while that is 0).
            if uid == 0 || (list.max_start != 0 && start <= list.max_start) {
                continue;
            }
            list.max_start = start;
            if list.chapters.len() >= MAX_CHAPTERS {
                list.complete = false;
                return Ok(());
            }
            // An end before the start is refused by `avpriv_new_chapter`; a missing end prints as N/A.
            if end.is_some_and(|end| start > end) {
                continue;
            }
            let id = uid as i64;
            let mut tags = TagList::default();
            tags.set_opt("title", title);
            let chapter = Chapter {
                id,
                time_base: Rational {
                    num: 1,
                    den: 1_000_000_000,
                },
                start,
                end,
                tags: Vec::new(),
            };
            // The same id again replaces the chapter it names (`avpriv_new_chapter`).
            match list.chapters.iter().position(|c| c.id == id) {
                Some(i) => {
                    if let (Some(slot), Some(t), Some(u)) =
                        (list.chapters.get_mut(i), list.tags.get_mut(i), list.uids.get_mut(i))
                    {
                        *slot = chapter;
                        *t = tags;
                        *u = uid;
                    }
                }
                None => {
                    list.chapters.push(chapter);
                    list.tags.push(tags);
                    list.uids.push(uid);
                }
            }
        }
    }
    Ok(())
}

/// A text element as FFmpeg keeps it (a C string); a string that is too long or not UTF-8 reads as absent.
fn tag_text(source: &mut dyn ByteSource, header: &ElementHeader) -> Result<Option<String>> {
    if header.data_size > MAX_TAG_VALUE as u64 {
        return Ok(None);
    }
    Ok(c_string(&read_payload(source, header)?))
}

fn read_info(source: &mut dyn ByteSource, header: &ElementHeader) -> Result<Info> {
    let mut info = Info::default();
    for child in children(source, header)? {
        match child.id {
            TIMESTAMP_SCALE => {
                let value = parse_uint(&read_payload(source, &child)?, child.offset)?;
                // FFmpeg treats a scale of 0 as the default.
                info.timestamp_scale = if value == 0 { DEFAULT_TIMESTAMP_SCALE } else { value };
            }
            DURATION => {
                let value = parse_float(&read_payload(source, &child)?, child.offset)?;
                info.duration_ticks = (value.is_finite() && value > 0.0).then_some(value);
            }
            TITLE => info.title = tag_text(source, &child)?,
            MUXING_APP => info.muxing_app = tag_text(source, &child)?,
            DATE_UTC => {
                let data = read_payload(source, &child)?;
                info.date_utc = <[u8; 8]>::try_from(data.as_slice()).ok().map(i64::from_be_bytes);
            }
            _ => {}
        }
    }
    if info.timestamp_scale > MAX_TIMESTAMP_SCALE {
        return Err(Malformed::new(header.offset, "TimestampScale above 2^32-1").into());
    }
    Ok(info)
}

/// Container duration in microseconds, computed as FFmpeg does (`matroskadec.c`: duration * scale * 1000 / 1000000).
fn duration_micros(ticks: f64, timestamp_scale: u64) -> Option<u64> {
    let micros = ticks * timestamp_scale as f64 * 1000.0 / 1_000_000.0;
    (micros >= 1.0 && micros < i64::MAX as f64).then_some(micros as u64)
}

fn gcd(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

/// The time base of every stream: `TimestampScale` nanoseconds, in lowest terms (`1/1000` for the default scale).
fn time_base(timestamp_scale: u64) -> Rational {
    let divisor = gcd(timestamp_scale, 1_000_000_000).max(1);
    Rational {
        num: timestamp_scale / divisor,
        den: 1_000_000_000 / divisor,
    }
}

fn read_tracks(source: &mut dyn ByteSource, header: &ElementHeader) -> Result<Vec<MatroskaTrack>> {
    let mut tracks = Vec::new();
    let mut entries = 0usize;
    let mut retained = RetainedBytes::default();
    for entry in children(source, header)? {
        if entry.id != TRACK_ENTRY {
            continue;
        }
        entries += 1;
        if entries > MAX_TRACKS {
            return Err(Malformed::new(entry.offset, "more tracks than the limit").into());
        }
        if let Some(track) = read_track(source, &entry)? {
            retained.add(track.codec_private.len(), entry.offset)?;
            tracks.push(track);
        }
    }
    Ok(tracks)
}

/// Reads one `TrackEntry`; `None` for a track type that is not a stream (complex, logo, buttons, control).
fn read_track(source: &mut dyn ByteSource, entry: &ElementHeader) -> Result<Option<MatroskaTrack>> {
    let mut track = MatroskaTrack {
        number: 0,
        uid: 0,
        kind: StreamKind::Data,
        codec_id: String::new(),
        codec_private: Vec::new(),
        language: "eng".to_owned(),
        is_default: true,
        is_forced: false,
        is_hearing_impaired: false,
        is_visual_impaired: false,
        is_commentary: false,
        original: None,
        default_duration_ns: None,
        name: None,
        codec_delay_ns: 0,
        lacing: true,
        content_encoded: false,
        content_encodings: None,
        video: None,
        audio: None,
    };
    let mut track_type = 0u64;
    let mut block_additions = false;
    for child in children(source, entry)? {
        let at = child.offset;
        match child.id {
            // `BlockAdditionMapping` (Dolby Vision configuration, ...): side data.
            BLOCK_ADDITION_MAPPING => block_additions = true,
            CONTENT_ENCODINGS => {
                track.content_encodings = (!track.content_encoded).then_some(child);
                track.content_encoded = true;
            }
            TRACK_NUMBER => track.number = uint(source, &child)?,
            TRACK_UID => track.uid = uint(source, &child)?,
            TRACK_TYPE => track_type = uint(source, &child)?,
            FLAG_DEFAULT => track.is_default = uint(source, &child)? != 0,
            FLAG_FORCED => track.is_forced = uint(source, &child)? != 0,
            FLAG_HEARING_IMPAIRED => track.is_hearing_impaired = uint(source, &child)? != 0,
            FLAG_VISUAL_IMPAIRED => track.is_visual_impaired = uint(source, &child)? != 0,
            FLAG_COMMENTARY => track.is_commentary = uint(source, &child)? != 0,
            FLAG_ORIGINAL => track.original = Some(uint(source, &child)? != 0),
            DEFAULT_DURATION => track.default_duration_ns = Some(uint(source, &child)?).filter(|&d| d > 0),
            id::NAME => track.name = tag_text(source, &child)?,
            id::CODEC_DELAY => track.codec_delay_ns = uint(source, &child)?,
            FLAG_LACING => track.lacing = uint(source, &child)? != 0,
            CODEC_ID => track.codec_id = text(source, &child)?,
            CODEC_PRIVATE => track.codec_private = read_payload(source, &child)?,
            id::LANGUAGE => track.language = text(source, &child)?,
            VIDEO => track.video = Some(read_video(source, &child, at)?),
            AUDIO => track.audio = Some(read_audio(source, &child)?),
            _ => {}
        }
    }
    if let (true, Some(video)) = (block_additions, track.video.as_mut()) {
        video.has_side_data = true;
    }
    track.kind = match track_type {
        TYPE_VIDEO => StreamKind::Video,
        TYPE_AUDIO => StreamKind::Audio,
        TYPE_SUBTITLE => StreamKind::Subtitle,
        _ => return Ok(None),
    };
    Ok(Some(track))
}

fn uint(source: &mut dyn ByteSource, header: &ElementHeader) -> Result<u64> {
    Ok(parse_uint(&read_payload(source, header)?, header.offset)?)
}

fn float(source: &mut dyn ByteSource, header: &ElementHeader) -> Result<f64> {
    Ok(parse_float(&read_payload(source, header)?, header.offset)?)
}

fn text(source: &mut dyn ByteSource, header: &ElementHeader) -> Result<String> {
    let data = read_payload(source, header)?;
    Ok(parse_string(&data, header.offset)?.to_owned())
}

fn dimension(value: u64, offset: u64) -> std::result::Result<u32, Malformed> {
    u32::try_from(value).map_err(|_| Malformed::new(offset, "picture size above 32 bits"))
}

fn read_video(source: &mut dyn ByteSource, header: &ElementHeader, offset: u64) -> Result<VideoTrack> {
    let mut video = VideoTrack {
        width: 0,
        height: 0,
        display_width: None,
        display_height: None,
        signal: crate::video_signal::ContainerVideo::default(),
        display_unit: 0,
        has_side_data: false,
        hdr: super::colour_hdr::ColourHdrMetadata::default(),
    };
    let (mut cropped, mut interlaced, mut colour_elements) = (false, 0u64, 0u32);
    for child in children(source, header)? {
        let value = |source: &mut dyn ByteSource| -> Result<u32> { Ok(dimension(uint(source, &child)?, offset)?) };
        match child.id {
            PIXEL_WIDTH => video.width = value(source)?,
            PIXEL_HEIGHT => video.height = value(source)?,
            id::DISPLAY_WIDTH => video.display_width = Some(value(source)?),
            id::DISPLAY_HEIGHT => video.display_height = Some(value(source)?),
            DISPLAY_UNIT => video.display_unit = uint(source, &child)?,
            PIXEL_CROP_BOTTOM | PIXEL_CROP_TOP | PIXEL_CROP_LEFT | PIXEL_CROP_RIGHT => {
                cropped |= uint(source, &child)? != 0;
            }
            // A stereo layout multiplies the display size, an interlaced picture has a field order of its own.
            STEREO_MODE => {
                video.signal.unsupported = true;
                video.has_side_data = true;
            }
            // `Projection`: a spherical or other projection becomes side data.
            PROJECTION => video.has_side_data = true,
            FLAG_INTERLACED => interlaced = uint(source, &child)?,
            COLOUR => {
                colour_elements += 1;
                read_colour(source, &child, &mut video.signal)?;
                video.hdr = super::colour_hdr::parse(source, &child)?;
            }
            _ => {}
        }
    }
    // `FlagInterlaced`: 2 is progressive, 1 interlaced (with a field order not read), 0 undetermined.
    match interlaced {
        2 => video.signal.progressive = true,
        1 => video.signal.unsupported = true,
        _ => {}
    }
    // A second `Colour` element would merge with the first in FFmpeg's parser; not reproduced.
    video.signal.unsupported |= cropped || colour_elements > 1;
    video.has_side_data |= cropped;
    Ok(video)
}

/// The colour fields of a `Colour` element that FFmpeg's `mkv_parse_video_color` copies to the stream (matroskadec.c:2306
/// to 2324): matrix, primaries, transfer and range, and the chroma siting when both directions are stated. A number
/// ffprobe cannot name leaves the answer to ffprobe. `MasteringMetadata`, `MaxCLL` and `MaxFALL` are read by `colour_hdr`.
fn read_colour(
    source: &mut dyn ByteSource,
    header: &ElementHeader,
    signal: &mut crate::video_signal::ContainerVideo,
) -> Result<()> {
    use crate::video_signal::ColourProperty;
    let (mut horz, mut vert) = (0u64, 0u64);
    for part in children(source, header)? {
        if !matches!(
            part.id,
            COLOUR_MATRIX | COLOUR_PRIMARIES | COLOUR_TRANSFER | COLOUR_RANGE | COLOUR_SITING_HORZ | COLOUR_SITING_VERT
        ) {
            continue;
        }
        let number = uint(source, &part)?;
        match part.id {
            COLOUR_MATRIX => colour_number(
                ColourProperty::Matrix,
                &[3],
                number,
                &mut signal.matrix,
                &mut signal.unsupported,
            ),
            COLOUR_PRIMARIES => colour_number(
                ColourProperty::Primaries,
                &[0, 3],
                number,
                &mut signal.primaries,
                &mut signal.unsupported,
            ),
            COLOUR_TRANSFER => colour_number(
                ColourProperty::Transfer,
                &[0, 3],
                number,
                &mut signal.transfer,
                &mut signal.unsupported,
            ),
            COLOUR_RANGE if (1..=2).contains(&number) => signal.color_range = u8::try_from(number).unwrap_or(0),
            COLOUR_SITING_HORZ => horz = number,
            COLOUR_SITING_VERT => vert = number,
            _ => {}
        }
    }
    // `av_chroma_location_pos_to_enum((horz - 1) << 7, (vert - 1) << 7)`, only when both are stated and below 3.
    signal.chroma_location = match (horz, vert) {
        (1, 1) => Some("topleft"),
        (2, 1) => Some("top"),
        (1, 2) => Some("left"),
        (2, 2) => Some("center"),
        _ => None,
    };
    Ok(())
}

/// Stores colour number `number` in `target` unless it is one of the `reserved` numbers FFmpeg skips; a number ffprobe cannot
/// name (or above 255) sets `unsupported`.
fn colour_number(
    property: crate::video_signal::ColourProperty,
    reserved: &[u8],
    number: u64,
    target: &mut u8,
    unsupported: &mut bool,
) {
    match u8::try_from(number) {
        Ok(n) if reserved.contains(&n) => {}
        Ok(n) if crate::video_signal::colour_number_named(property, n) => *target = n,
        _ => *unsupported = true,
    }
}

fn read_audio(source: &mut dyn ByteSource, header: &ElementHeader) -> Result<AudioTrack> {
    let mut audio = AudioTrack {
        sampling_frequency: DEFAULT_SAMPLING_FREQUENCY,
        output_sampling_frequency: None,
        channels: 1,
        bit_depth: None,
    };
    for child in children(source, header)? {
        match child.id {
            id::SAMPLING_FREQUENCY => audio.sampling_frequency = float(source, &child)?,
            id::OUTPUT_SAMPLING_FREQUENCY => audio.output_sampling_frequency = Some(float(source, &child)?),
            id::CHANNELS => audio.channels = uint(source, &child)?,
            id::BIT_DEPTH => audio.bit_depth = Some(uint(source, &child)?),
            _ => {}
        }
    }
    Ok(audio)
}

/// The channel layout FFmpeg's default for a channel count has, except 6-channel AC-3 (its bitstream says side
/// channels). Codec bitstreams are not parsed here, so layouts a decoder reads from the stream are not reproduced.
fn layout_name(codec: &str, channels: u32) -> Option<&'static str> {
    Some(match (codec, channels) {
        ("ac3" | "eac3", 6) => "5.1(side)",
        ("vorbis", 3) => "3.0",
        ("vorbis", 4) => "quad",
        (_, 1) => "mono",
        (_, 2) => "stereo",
        (_, 3) => "2.1",
        (_, 4) => "4.0",
        (_, 5) => "5.0",
        (_, 6) => "5.1",
        (_, 7) => "6.1",
        (_, 8) => "7.1",
        _ => return None,
    })
}

/// The STREAMINFO of a Matroska FLAC track's `CodecPrivate`: `fLaC`, a last-block header for 34 bytes, the 34 bytes; 16 or 24
/// bits only.
fn flac_stream_info(private: &[u8]) -> Option<crate::flac_streaminfo::FlacStreamInfo> {
    if private.len() != 42 || private.get(..8)? != [b'f', b'L', b'a', b'C', 0x80, 0, 0, 34] {
        return None;
    }
    let info = crate::flac_streaminfo::parse(private.get(8..)?).ok()?;
    matches!(info.bits_per_sample, 16 | 24).then_some(info)
}

/// A sample rate in Hz from a float element (FFmpeg truncates); `None` for zero, negative, NaN or above 32 bits.
fn hertz(value: f64) -> Option<u32> {
    (value >= 1.0 && value <= f64::from(u32::MAX)).then_some(value as u32)
}

/// The aspect ratio, field order and colour of a track: H.264 and HEVC (which the direct-stream remux
/// needs for the `fiel` and `colr` boxes; the probe still leaves an HEVC stream to ffprobe, it has no `ffprobe_extra`) from
/// `CodecPrivate`'s SPS and the container's elements; other video codecs are not known; streams that are not video have none.
fn video_signal(
    track: &MatroskaTrack,
    codec: &CodecId,
    video: Option<&VideoTrack>,
) -> crate::video_signal::VideoSignal {
    use crate::video_signal::{VideoSignal, av1, h264, hevc};
    if track.kind != StreamKind::Video {
        return VideoSignal {
            known: true,
            ..VideoSignal::default()
        };
    }
    let (Some(video), CodecId::H264 | CodecId::Hevc | CodecId::Av1) = (video, codec) else {
        return VideoSignal::default();
    };
    let mut container = video.signal;
    // The display size gives the sample aspect ratio (`mkv_parse_video`): `display / pixel`, for the units that count.
    if video.display_unit < 4 {
        let (w, h) = (u64::from(video.width), u64::from(video.height));
        let dw = video.display_width.map_or(w, u64::from);
        let dh = video.display_height.map_or(h, u64::from);
        container.sample_aspect_ratio = Some((h.saturating_mul(dw), w.saturating_mul(dh)));
    }
    if *codec == CodecId::Hevc {
        let sps = crate::hevc_sps::sps_of_hvcc(&track.codec_private).ok().flatten();
        return hevc(container, sps, video.width, video.height);
    }
    if *codec == CodecId::Av1 {
        let sequence = crate::av1_config::parse_av1_config_record(&track.codec_private)
            .ok()
            .and_then(|c| c.sequence);
        return av1(container, sequence, video.width, video.height);
    }
    let sps = crate::h264_sps::sps_of_avcc(&track.codec_private).ok().flatten();
    h264(container, sps, video.width, video.height)
}

/// The sync header of the first packet of AC-3 or E-AC-3 stream `index`, when every packet read agrees with it and with the
/// track's channel count and sample rate (a stream whose frames change is left to ffprobe), and the layout is a named one.
fn ac3_stream_header(
    source: &mut dyn ByteSource,
    packets: &[crate::remux::session::Packet],
    index: usize,
    streams: &[StreamInfo],
) -> Option<crate::ac3_header::Ac3Header> {
    let stream = streams.get(index)?;
    if stream.kind != StreamKind::Audio || !matches!(stream.codec, CodecId::Ac3 | CodecId::Eac3) {
        return None;
    }
    let mut first: Option<crate::ac3_header::Ac3Header> = None;
    // The sync header is in the first 32 bytes; one buffer for every packet, none allocated per packet.
    let mut buffer = [0u8; 32];
    for packet in packets.iter().filter(|p| p.stream == index) {
        let bytes = buffer.get_mut(..usize::try_from(packet.data.size).ok()?.min(32))?;
        source.read_exact_at(packet.data.offset, bytes).ok()?;
        let header = crate::ac3_header::parse(bytes).ok()?;
        match &first {
            None => first = Some(header),
            Some(f)
                if f.sample_rate == header.sample_rate
                    && f.channels == header.channels
                    && f.channel_layout_mask == header.channel_layout_mask
                    && f.bit_rate == header.bit_rate
                    && f.bitstream_id == header.bitstream_id => {}
            Some(_) => return None,
        }
    }
    let header = first?;
    // E-AC-3 dependent substreams or an unnamed layout change what the decoder reports.
    let independent = header.frame_type.is_none_or(|t| t == 0) && header.substream_id.is_none_or(|s| s == 0);
    (independent
        && header.channel_layout().is_some()
        && Some(header.sample_rate) == stream.sample_rate
        && Some(header.channels) == stream.channels
        && stream.channel_layout == header.channel_layout())
    .then_some(header)
}

/// The largest first video packet read to check its NAL units; a larger one is left to ffprobe.
const MAX_FIRST_PACKET_BYTES: u32 = 4 << 20;

/// Whether the first packet of H.264/HEVC stream `index` lies inside the file and splits into NAL units as FFmpeg's
/// decoder splits it (`nal_split`); true for other streams.
fn first_video_packet_splits(
    source: &mut dyn ByteSource,
    packets: &[crate::remux::session::Packet],
    index: usize,
    streams: &[StreamInfo],
) -> bool {
    let Some(stream) = streams.get(index) else {
        return false;
    };
    if stream.kind != StreamKind::Video || !matches!(stream.codec, CodecId::H264 | CodecId::Hevc) {
        return true;
    }
    let Some(length_size) = crate::nal_split::length_size(stream.codec == CodecId::Hevc, &stream.codec_private) else {
        return false;
    };
    let Some(packet) = packets.iter().find(|p| p.stream == index) else {
        return false;
    };
    if packet.data.size > MAX_FIRST_PACKET_BYTES {
        return false;
    }
    let mut bytes = vec![0_u8; usize::try_from(packet.data.size).unwrap_or(0)];
    if source.read_exact_at(packet.data.offset, &mut bytes).is_err() {
        return false;
    }
    crate::nal_split::splits(&bytes, length_size)
}

/// The sync header of the first packet of DTS stream `index`, when every packet read agrees with it and with the
/// track's channel count and sample rate (a stream whose frames change is left to ffprobe). Core-only streams only:
/// FFmpeg's decoder names another profile (DTS-ES, 96/24, DTS-HD) and may drop the bit rate when the core carries an
/// extension or the packet holds more than the core frame (an extension substream), and only the channel arrangements
/// whose layout name was measured (`DtsHeader::core_layout`).
fn dts_stream_header(
    source: &mut dyn ByteSource,
    packets: &[crate::remux::session::Packet],
    index: usize,
    streams: &[StreamInfo],
) -> Option<crate::dts_header::DtsHeader> {
    let stream = streams.get(index)?;
    if stream.kind != StreamKind::Audio || stream.codec != CodecId::Dts {
        return None;
    }
    let mut first: Option<crate::dts_header::DtsHeader> = None;
    // The core header is 18 bytes.
    let mut buffer = [0u8; 32];
    for packet in packets.iter().filter(|p| p.stream == index) {
        let bytes = buffer.get_mut(..usize::try_from(packet.data.size).ok()?.min(32))?;
        source.read_exact_at(packet.data.offset, bytes).ok()?;
        let header = crate::dts_header::parse(bytes).ok()?;
        if header.extension_audio_present
            || header.bit_rate.is_none()
            || header.core_layout().is_none()
            || header.frame_size != packet.data.size
        {
            return None;
        }
        match &first {
            None => first = Some(header),
            Some(f)
                if f.sample_rate == header.sample_rate
                    && f.channels == header.channels
                    && f.audio_mode == header.audio_mode
                    && f.bit_rate == header.bit_rate => {}
            Some(_) => return None,
        }
    }
    let header = first?;
    (Some(header.sample_rate) == stream.sample_rate && Some(u32::from(header.channels)) == stream.channels)
        .then_some(header)
}

/// The maximum offset within a TrueHD packet where a major-sync header may begin.
const TRUEHD_MAJOR_SYNC_SEARCH_BYTES: usize = 32;

/// The major-sync header of TrueHD stream `index` from its first packet, when found within
/// [`TRUEHD_MAJOR_SYNC_SEARCH_BYTES`] and agreeing with the track's channel count and sample rate.
fn truehd_stream_header(
    source: &mut dyn ByteSource,
    packets: &[crate::remux::session::Packet],
    index: usize,
    streams: &[StreamInfo],
) -> Option<crate::mlp_header::MlpHeader> {
    let stream = streams.get(index)?;
    if stream.kind != StreamKind::Audio || stream.codec != CodecId::TrueHd {
        return None;
    }
    let first_packet = packets.iter().find(|p| p.stream == index)?;
    let packet_size = usize::try_from(first_packet.data.size).ok()?;
    let to_read = packet_size.min(128);
    let mut buffer = [0u8; 128];
    let bytes = buffer.get_mut(..to_read)?;
    source.read_exact_at(first_packet.data.offset, bytes).ok()?;

    let sync_bytes = 0xf872_6fba_u32.to_be_bytes();
    let search_limit = to_read.min(TRUEHD_MAJOR_SYNC_SEARCH_BYTES);
    let sync_pos = bytes
        .get(..search_limit)?
        .windows(sync_bytes.len())
        .position(|w| w == sync_bytes)?;

    let header = crate::mlp_header::parse(bytes.get(sync_pos..)?).ok()?;
    (Some(header.sample_rate) == stream.sample_rate
        && Some(u32::from(header.channels)) == stream.channels
        && header.ffprobe_layout().is_some())
    .then_some(header)
}

/// The MPEG audio header of the first packet of MP3 stream `index`, when every packet read agrees with it and with
/// the track's channel count and sample rate (a stream whose frames change is left to ffprobe).
fn mp3_stream_header(
    source: &mut dyn ByteSource,
    packets: &[crate::remux::session::Packet],
    index: usize,
    streams: &[StreamInfo],
) -> Option<crate::mpeg_audio_header::MpegAudioHeader> {
    let stream = streams.get(index)?;
    if stream.kind != StreamKind::Audio || stream.codec != CodecId::Mp3 {
        return None;
    }
    let mut first: Option<crate::mpeg_audio_header::MpegAudioHeader> = None;
    let mut buffer = [0u8; 32];
    for packet in packets.iter().filter(|p| p.stream == index) {
        let bytes = buffer.get_mut(..usize::try_from(packet.data.size).ok()?.min(32))?;
        source.read_exact_at(packet.data.offset, bytes).ok()?;
        let header = crate::mpeg_audio_header::parse(bytes).ok()?;
        if header.layer != 3 {
            return None;
        }
        match &first {
            None => first = Some(header),
            Some(f)
                if f.sample_rate == header.sample_rate
                    && f.channels == header.channels
                    && f.bit_rate == header.bit_rate => {}
            Some(_) => return None,
        }
    }
    let header = first?;
    (Some(header.sample_rate) == stream.sample_rate && Some(u32::from(header.channels)) == stream.channels)
        .then_some(header)
}

/// The Vorbis identification header parsed from `stream`'s Xiph-laced `CodecPrivate`, when it agrees with the track's
/// channel count and sample rate.
fn vorbis_stream_header(stream: &StreamInfo) -> Option<crate::vorbis_header::VorbisHeader> {
    if stream.kind != StreamKind::Audio || stream.codec != CodecId::Vorbis {
        return None;
    }
    let data = &stream.codec_private;
    // Matroska stores the 3 Vorbis headers Xiph-laced: byte 0 is num_packets - 1 (must be 2).
    if data.first().copied()? != 2 {
        return None;
    }
    let mut pos = 1;
    let mut len0 = 0usize;
    loop {
        let b = *data.get(pos)?;
        pos += 1;
        len0 = len0.checked_add(usize::from(b))?;
        if b != 255 {
            break;
        }
    }
    let mut len1 = 0usize;
    loop {
        let b = *data.get(pos)?;
        pos += 1;
        len1 = len1.checked_add(usize::from(b))?;
        if b != 255 {
            break;
        }
    }
    let payload_len = data.len().checked_sub(pos)?;
    let _len2 = payload_len.checked_sub(len0)?.checked_sub(len1)?;
    let p0_end = pos.checked_add(len0)?;
    let p0 = data.get(pos..p0_end)?;
    let header = crate::vorbis_header::parse(p0).ok()?;
    if Some(header.sample_rate) != stream.sample_rate || Some(u32::from(header.channels)) != stream.channels {
        return None;
    }
    Some(header)
}

/// The time base of an attachment stream: `avformat_new_stream`'s default of 90 kHz.
const ATTACHMENT_TIME_BASE: Rational = Rational { num: 1, den: 90_000 };

/// FFmpeg appends the attachment streams after the tracks (`matroska_read_header`). They inherit the file's start
/// and duration (`fill_all_stream_timings`, demux.c:1799), in the default 90 kHz time base. Add the streams after
/// packet analysis so attached pictures do not count as tracks whose first Matroska block still needs to be found.
fn append_attachment_streams(source: &mut dyn ByteSource, result: &mut MatroskaProbe, tags: &ReadTags) -> bool {
    if !result.attachments.probe_complete {
        return false;
    }
    let format = &result.probe.format;
    let start = format
        .start_time
        .and_then(|time| time.in_units(ATTACHMENT_TIME_BASE.den));
    let duration = format.duration.and_then(|time| time.in_units(ATTACHMENT_TIME_BASE.den));
    let tags_complete = tags.complete && !tags.targets_attachments();
    let mut remaining_picture_bytes = MAX_METADATA_BOX_SIZE;
    let mut streams = Vec::new();
    for (index, file) in (result.probe.streams.len()..).zip(&result.attachments.files) {
        let mut stream = if let Some(kind) = file.picture_kind() {
            let Some(remaining) = remaining_picture_bytes.checked_sub(file.size) else {
                return false;
            };
            remaining_picture_bytes = remaining;
            let Some(picture) = attachment_picture(source, index, file, kind, format.duration) else {
                return false;
            };
            picture
        } else if file.mime.starts_with("image/") {
            return false;
        } else {
            file_attachment_stream(index, file, format.duration)
        };
        let mut stream_tags = TagList::default();
        stream_tags.set("filename", file.filename.clone());
        stream_tags.set("mimetype", file.mime.clone());
        stream_tags.set_opt("title", file.description.clone());
        stream.tags = stream_tags.entries;
        stream.tags_complete = stream_tags.complete && tags_complete;
        if let (Some(extra), Some(start), Some(duration)) = (stream.ffprobe_extra.as_mut(), start, duration) {
            extra.start_pts = start;
            extra.duration_ts = Some(duration);
        } else {
            stream.ffprobe_extra = None;
        }
        streams.push(stream);
    }
    result.probe.streams.extend(streams);
    true
}

/// The Matroska attached packet is exposed as video by `ff_add_attached_pic`, with the stream ID unset.
fn attachment_picture(
    source: &mut dyn ByteSource,
    index: usize,
    file: &Attachment,
    kind: PictureKind,
    duration: Option<TimeValue>,
) -> Option<StreamInfo> {
    if kind == PictureKind::Unsupported || file.size > MAX_COVER_ART_BYTES as u64 {
        return None;
    }
    let data = read_loadable(source, file.data_offset, file.size).ok()?;
    let image = match kind {
        PictureKind::Jpeg if data.ends_with(&[0xff, 0xd9]) => {
            let image = parse_jpeg(&data)?;
            // SOF validation inspects at most 64 KiB of header, independently of the compressed image size.
            let header = crate::mjpeg_sof::parse(data.get(..64 * 1024).unwrap_or(&data)).ok()?;
            (image.pix_fmt == header.pixel_format).then_some(image)
        }
        PictureKind::Png if png_picture_chunks(&data).is_some() => {
            let image = parse_png(&data)?;
            let header = crate::png_ihdr::parse(&data).ok()?;
            (image.pix_fmt == header.pixel_format && !header.interlaced).then_some(image)
        }
        _ => None,
    }?;
    let mut stream = stream_info_from_cover(image, index, duration);
    stream.ffprobe_extra.as_mut()?.id = None;
    Some(stream)
}

/// Check chunk framing through IEND. The shared cover reader models pHYs; leave colour, animation and unknown
/// ancillary chunks to the PNG decoder (the dispatch in `decode_frame_common`, pngdec.c).
fn png_picture_chunks(data: &[u8]) -> Option<()> {
    let mut chunks = data.get(8..)?;
    let mut has_image_data = false;
    for _ in 0..MAX_BOXES {
        let size = u32::from_be_bytes(chunks.get(..4)?.try_into().ok()?) as usize;
        let kind = chunks.get(4..8)?;
        let rest = chunks.get(size.checked_add(12)?..)?;
        match kind {
            b"IHDR" | b"PLTE" | b"pHYs" | b"tEXt" => {}
            b"IDAT" if !has_image_data && size != 0 => {
                // The PNG decoder passes IDAT to zlib (`pngdec.c`). Require the first data chunk to start with a
                // DEFLATE header, a 32 KiB or smaller window, no dictionary, and the header checksum.
                let [method, flags, ..] = chunks.get(8..8 + size)? else {
                    return None;
                };
                if method & 0x0f != 8
                    || method >> 4 > 7
                    || flags & 0x20 != 0
                    || u16::from_be_bytes([*method, *flags]) % 31 != 0
                {
                    return None;
                }
                has_image_data = true;
            }
            b"IDAT" => {}
            b"IEND" => return (has_image_data && size == 0 && rest.is_empty()).then_some(()),
            _ => return None,
        }
        chunks = rest;
    }
    None
}

/// Opaque file attachments carry their payload as codec extradata with the codec inferred from the MIME type.
fn file_attachment_stream(index: usize, file: &Attachment, container_duration: Option<TimeValue>) -> StreamInfo {
    let codec = file.codec().unwrap_or_else(|| CodecId::Other(String::new()));
    let long_name = crate::codec_long_name::long_name(&codec).unwrap_or("");
    StreamInfo {
        index,
        kind: StreamKind::Attachment,
        codec,
        profile: None,
        width: None,
        height: None,
        pix_fmt: None,
        sample_rate: None,
        channels: None,
        channel_layout: None,
        level: None,
        bits_per_raw_sample: None,
        nal_length_size: None,
        codec_tag: 0,
        r_frame_rate: Some(ZERO_RATE),
        avg_frame_rate: Some(ZERO_RATE),
        time_base: ATTACHMENT_TIME_BASE,
        duration: container_duration,
        language: None,
        disposition: Disposition::default(),
        bit_rate: None,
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
            sample_fmt: None,
            bits_per_sample: 0,
            initial_padding: 0,
            id: None,
            start_pts: 0,
            duration_ts: None,
            extradata_size: usize::try_from(file.size).unwrap_or(usize::MAX),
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

fn stream_info(
    index: usize,
    track: &MatroskaTrack,
    time_base: Rational,
    container_duration: Option<TimeValue>,
) -> StreamInfo {
    let bit_depth = track.audio.as_ref().and_then(|a| a.bit_depth).unwrap_or(0);
    let codec = match (track.codec_id.as_str(), bit_depth) {
        ("A_PCM/INT/LIT", 16) => CodecId::PcmS16le,
        ("A_PCM/INT/BIG", 16) => CodecId::PcmS16be,
        // Other depths are other codecs (`pcm_s24le`, `pcm_s32le`, ...): not named here, so the stream is left to ffprobe.
        (id @ ("A_PCM/INT/LIT" | "A_PCM/INT/BIG"), _) => CodecId::Other(id.to_owned()),
        (id, _) => CodecId::from_matroska(id),
    };
    let video = track.video.as_ref().filter(|_| track.kind == StreamKind::Video);
    let audio = track.audio.as_ref().filter(|_| track.kind == StreamKind::Audio);
    let channels = audio.and_then(|a| u32::try_from(a.channels).ok()).filter(|&c| c > 0);
    // Frame rates: `DefaultDuration` of a video track; the other kinds print 0/0.
    let (r_frame_rate, avg_frame_rate) = match track.kind {
        StreamKind::Video => match track.default_duration_ns.and_then(frame_rate::matroska) {
            Some((average, real)) => (real, Some(average)),
            None => (None, None),
        },
        _ => (Some(ZERO_RATE), Some(ZERO_RATE)),
    };
    // The codec configuration record in `CodecPrivate` (`avcC`, `hvcC`, `av1C`): profile, level, pixel format.
    let record = if matches!(track.kind, StreamKind::Video | StreamKind::Audio) {
        crate::codec_config::parse_matroska(&codec, &track.codec_private).unwrap_or_default()
    } else {
        crate::codec_config::VideoConfig::default()
    };
    let mut signal = video_signal(track, &codec, video);
    let mut pix_fmt = record.pix_fmt.map(str::to_owned);
    if let Some(video) = video {
        pix_fmt = crate::video_signal::decoder_pix_fmt(
            &codec,
            &video.signal,
            &track.codec_private,
            pix_fmt,
            &mut signal.known,
        );
    }
    StreamInfo {
        index,
        side_data: Vec::new(),
        // Video side data (projection, cropping, Dolby Vision block additions) is not looked for yet.
        side_data_absent: false,
        kind: track.kind,
        profile: record.profile.map(str::to_owned),
        width: video.map(|v| v.width),
        height: video.map(|v| v.height),
        pix_fmt,
        level: record.level,
        bits_per_raw_sample: record.bits_per_raw_sample,
        nal_length_size: record.nal_length_size,
        // Opus always decodes at 48 kHz whatever rate the file says (the 8 kHz fixture is reported as 48000 by FFmpeg).
        sample_rate: audio.and_then(|a| match codec {
            CodecId::Opus => Some(OPUS_SAMPLE_RATE),
            _ => hertz(a.output_sampling_frequency.unwrap_or(a.sampling_frequency)),
        }),
        channels,
        channel_layout: if codec == CodecId::Opus {
            crate::opus_head::parse(
                Some(&track.codec_private),
                channels.and_then(|c| u8::try_from(c).ok()).unwrap_or(2),
            )
            .ok()
            .and_then(|head| head.channel_layout)
        } else if codec == CodecId::Aac {
            // The layout is the one the AudioSpecificConfig's channel configuration names, not the default for the count.
            crate::mpeg4audio::ffprobe_layout(&track.codec_private).filter(|_| channels.is_some())
        } else {
            channels.and_then(|c| layout_name(codec.ffprobe_name(), c))
        },
        codec_tag: 0,
        r_frame_rate,
        avg_frame_rate,
        time_base,
        // FFmpeg gives a stream the container duration when it saw no timestamped packet of it while probing; text
        // subtitles are sparse, so they get it. For audio and video that depends on the decoder probing: not reproduced.
        duration: (track.kind == StreamKind::Subtitle)
            .then_some(container_duration)
            .flatten(),
        // FFmpeg sets the language tag unless it is `und` (`matroskadec.c`, read for the rule).
        language: (track.language != "und").then(|| track.language.clone()),
        disposition: Disposition {
            default: track.is_default,
            dub: track.original == Some(false),
            original: track.original == Some(true),
            comment: track.is_commentary,
            forced: track.is_forced,
            hearing_impaired: track.is_hearing_impaired,
            visual_impaired: track.is_visual_impaired,
            attached_pic: false,
        },
        sample_aspect_ratio: signal.sample_aspect_ratio,
        display_aspect_ratio: signal.display_aspect_ratio,
        field_order: signal.field_order,
        color_range: signal.color_range,
        color_space: signal.color_space,
        color_transfer: signal.color_transfer,
        color_primaries: signal.color_primaries,
        video_signal_known: signal.known,
        ffprobe_extra: None,
        // FFmpeg's Matroska demuxer states no stream bit rate or frame count.
        bit_rate: None,
        nb_frames: None,
        // The probe fills the tags once all `Tags` elements are read.
        tags: Vec::new(),
        tags_complete: true,
        codec_private: track.codec_private.clone(),
        codec,
    }
}

#[cfg(test)]
mod tests {
    /// the STREAMINFO of a Matroska FLAC `CodecPrivate` (`fLaC`, a last-block header, 34 bytes), 16 or 24 bits.
    #[test]
    fn flac_stream_info_reads_only_a_lone_streaminfo() {
        let flac = include_bytes!("../../tests/fixtures/flac/flac_stereo_48k_16.flac");
        let mut private = vec![b'f', b'L', b'a', b'C', 0x80, 0, 0, 34];
        private.extend(&flac[8..42]);
        let parsed = flac_stream_info(&private).expect("a lone STREAMINFO");
        assert_eq!(
            (parsed.sample_rate, parsed.channels, parsed.bits_per_sample),
            (48_000, 2, 16)
        );
        // More blocks after it (a comment with a channel mask), or a wrong length: left to ffprobe.
        let mut more = private.clone();
        more[4] = 0;
        assert!(flac_stream_info(&more).is_none());
        assert!(flac_stream_info(&private[..41]).is_none());
    }

    use super::*;
    use crate::malformed::Error;
    use crate::source::SliceSource;

    /// An element with a size field of up to 4 bytes.
    fn el(id: &[u8], payload: &[u8]) -> Vec<u8> {
        let mut out = id.to_vec();
        out.extend_from_slice(&[0x10 | (payload.len() >> 24) as u8, (payload.len() >> 16) as u8]);
        out.extend_from_slice(&[(payload.len() >> 8) as u8, payload.len() as u8]);
        out.extend_from_slice(payload);
        out
    }

    fn uint_el(id: &[u8], value: u8) -> Vec<u8> {
        el(id, &[value])
    }

    fn ebml(doc_type: &[u8]) -> Vec<u8> {
        el(&[0x1A, 0x45, 0xDF, 0xA3], &el(&[0x42, 0x82], doc_type))
    }

    fn video_track() -> Vec<u8> {
        el(
            &[0xAE],
            &[
                uint_el(&[0xD7], 1),
                uint_el(&[0x83], 1),
                el(&[0x86], b"V_VP9"),
                el(&[0xE0], &[uint_el(&[0xB0], 64), uint_el(&[0xBA], 36)].concat()),
            ]
            .concat(),
        )
    }

    fn file(tracks: &[Vec<u8>], info: &[u8]) -> Vec<u8> {
        let segment = [
            el(&[0x15, 0x49, 0xA9, 0x66], info),
            el(&[0x16, 0x54, 0xAE, 0x6B], &tracks.concat()),
        ]
        .concat();
        [ebml(b"webm"), el(&[0x18, 0x53, 0x80, 0x67], &segment)].concat()
    }

    fn reason(data: &[u8]) -> Malformed {
        match probe_detailed(&mut SliceSource::new(data)) {
            Err(Error::Malformed(m)) => m,
            other => panic!("expected Malformed, got {other:?}"),
        }
    }

    #[test]
    fn probe_absent_elements_take_the_rfc_defaults() {
        let result = probe_detailed(&mut SliceSource::new(&file(&[video_track()], &[]))).expect("valid");
        let track = &result.tracks[0];
        assert_eq!(
            (track.language.as_str(), track.is_default, track.is_forced),
            ("eng", true, false)
        );
        assert_eq!(result.timestamp_scale, 1_000_000);
        assert_eq!(result.probe.format.duration_ms(), None);
        assert_eq!(result.probe.format.bit_rate, None);
        assert_eq!(result.probe.streams[0].time_base, Rational { num: 1, den: 1000 });
    }

    #[test]
    fn probe_other_track_types_are_not_streams() {
        let complex = el(&[0xAE], &[uint_el(&[0xD7], 2), uint_el(&[0x83], 3)].concat());
        let result = probe(&mut SliceSource::new(&file(&[complex, video_track()], &[]))).expect("valid");
        assert_eq!(result.streams.len(), 1);
        assert_eq!(result.streams[0].index, 0);
    }

    #[test]
    fn probe_duration_uses_ffmpegs_microsecond_arithmetic_and_time_scale() {
        // 2500.5 ticks of 500 us: 1,250,250 us; the format duration is rounded to milliseconds.
        let info = [
            el(&[0x2A, 0xD7, 0xB1], &500_000u32.to_be_bytes()),
            el(&[0x44, 0x89], &2500.5f64.to_be_bytes()),
        ]
        .concat();
        let data = file(&[video_track()], &info);
        let result = probe(&mut SliceSource::new(&data)).expect("valid");
        assert_eq!(result.format.duration_ms(), Some(1250));
        assert_eq!(
            result.format.bit_rate,
            Some((data.len() as f64 * 8.0 * 1e6 / 1_250_250.0) as u64)
        );
        assert_eq!(result.streams[0].time_base, Rational { num: 1, den: 2000 });
    }

    #[test]
    fn probe_hostile_values_are_malformed_or_ignored() {
        assert!(reason(b"\x1A\x45\xDF\xA3\x80").reason.contains("Segment"));
        // A picture size above 32 bits, and an integer longer than 8 bytes.
        let track = |width: &[u8]| {
            el(
                &[0xAE],
                &[uint_el(&[0x83], 1), el(&[0xE0], &el(&[0xB0], width))].concat(),
            )
        };
        assert!(
            reason(&file(&[track(&[1, 0, 0, 0, 0])], &[]))
                .reason
                .contains("32 bits")
        );
        assert!(reason(&file(&[track(&[1; 9])], &[])).reason.contains("8 bytes"));
        // TimestampScale above the 32-bit limit.
        let scale = el(&[0x2A, 0xD7, 0xB1], &[1, 0, 0, 0, 0]);
        assert!(
            reason(&file(&[video_track()], &scale))
                .reason
                .contains("TimestampScale")
        );
        // NaN and negative durations are no duration.
        for bad in [f64::NAN, -1.0, f64::INFINITY] {
            let info = el(&[0x44, 0x89], &bad.to_be_bytes());
            let result = probe(&mut SliceSource::new(&file(&[video_track()], &info))).expect("valid");
            assert_eq!(result.format.duration_ms(), None);
        }
    }

    #[test]
    fn probe_more_tracks_than_the_limit_is_malformed() {
        let tracks: Vec<Vec<u8>> = (0..=MAX_TRACKS).map(|_| el(&[0xAE], &[])).collect();
        assert!(reason(&file(&tracks, &[])).reason.contains("tracks"));
    }

    fn simple_tag(name: &str, string: &str, nested: &[u8]) -> Vec<u8> {
        el(
            &[0x67, 0xC8],
            &[
                el(&[0x45, 0xA3], name.as_bytes()),
                el(&[0x44, 0x87], string.as_bytes()),
                nested.to_vec(),
            ]
            .concat(),
        )
    }

    fn with_tags(tags: &[Vec<u8>], info: &[u8]) -> Vec<u8> {
        let mut data = file(&[video_track()], info);
        // The Segment is the last element and its size field has 4 bytes: add the Tags element and grow the size.
        let segment_at = data
            .windows(4)
            .position(|w| w == [0x18, 0x53, 0x80, 0x67])
            .expect("segment")
            + 4;
        let tags = el(&[0x12, 0x54, 0xC3, 0x67], &tags.concat());
        let size = u32::from_be_bytes([
            data[segment_at],
            data[segment_at + 1],
            data[segment_at + 2],
            data[segment_at + 3],
        ]) & 0x0FFF_FFFF;
        data.extend_from_slice(&tags);
        data[segment_at..segment_at + 4].copy_from_slice(&(0x1000_0000 | (size + tags.len() as u32)).to_be_bytes());
        data
    }

    #[test]
    fn probe_reads_info_and_tags_in_ffmpegs_order_and_replaces_keys_without_regard_to_case() {
        let info = [el(&[0x7B, 0xA9], b"A title"), el(&[0x4D, 0x80], b"Muxer 1")].concat();
        let tag = el(
            &[0x73, 0x73],
            &[
                simple_tag("ENCODER", "Tag encoder", &[]),
                simple_tag("ARTIST", "Me", &[]),
            ]
            .concat(),
        );
        let result = probe(&mut SliceSource::new(&with_tags(&[tag], &info))).expect("valid");
        let tags: Vec<_> = result
            .format
            .tags
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        // `encoder` (MuxingApp) was replaced by `ENCODER`, which goes to the end.
        assert_eq!(
            tags,
            [("title", "A title"), ("ENCODER", "Tag encoder"), ("ARTIST", "Me")]
        );
        assert!(result.format.tags_complete);
    }

    #[test]
    fn probe_nested_tags_beyond_the_depth_limit_are_incomplete_and_do_not_recurse() {
        let mut nested = simple_tag("LEAF", "x", &[]);
        for depth in 0..200 {
            nested = simple_tag(&format!("N{depth}"), "v", &nested);
        }
        let tag = el(&[0x73, 0x73], &nested);
        let result = probe(&mut SliceSource::new(&with_tags(&[tag], &[]))).expect("valid");
        assert!(!result.format.tags_complete);
        // The levels within the limit are still there, prefixed by their parents.
        assert!(
            result.format.tags.iter().any(|(k, _)| k.starts_with("N199/N198")),
            "{:?}",
            result.format.tags
        );
    }

    #[test]
    fn probe_tags_for_a_track_go_to_its_stream_and_tags_for_a_missing_track_are_dropped() {
        let uid = |n: u8| el(&[0x63, 0xC5], &[n]);
        let targeted = |n: u8| {
            el(
                &[0x73, 0x73],
                &[el(&[0x63, 0xC0], &uid(n)), simple_tag("KEY", &format!("for {n}"), &[])].concat(),
            )
        };
        let track = el(
            &[0xAE],
            &[
                uint_el(&[0xD7], 1),
                uint_el(&[0x73, 0xC5], 7),
                uint_el(&[0x83], 1),
                el(&[0x86], b"V_VP9"),
                el(&[0x53, 0x6E], b"Named"),
            ]
            .concat(),
        );
        let mut data = file(&[track], &[]);
        let segment_at = data
            .windows(4)
            .position(|w| w == [0x18, 0x53, 0x80, 0x67])
            .expect("segment")
            + 4;
        let tags = el(&[0x12, 0x54, 0xC3, 0x67], &[targeted(7), targeted(9)].concat());
        let size = u32::from_be_bytes([
            data[segment_at],
            data[segment_at + 1],
            data[segment_at + 2],
            data[segment_at + 3],
        ]) & 0x0FFF_FFFF;
        data.extend_from_slice(&tags);
        data[segment_at..segment_at + 4].copy_from_slice(&(0x1000_0000 | (size + tags.len() as u32)).to_be_bytes());
        let result = probe(&mut SliceSource::new(&data)).expect("valid");
        let stream_tags: Vec<_> = result.streams[0]
            .tags
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        assert_eq!(stream_tags, [("title", "Named"), ("KEY", "for 7")]);
        assert!(result.format.tags.is_empty());
    }

    /// A `Chapters` element with one chapter (`uid`, starting at `start` ms).
    fn chapters_el(uid: u8, start: u8) -> Vec<u8> {
        el(
            &[0x10, 0x43, 0xA7, 0x70],
            &el(
                &[0x45, 0xB9],
                &el(
                    &[0xB6],
                    &[uint_el(&[0x73, 0xC4], uid), uint_el(&[0x91], start)].concat(),
                ),
            ),
        )
    }

    /// A file whose segment holds a `SeekHead` naming the element at `seek_to` (an index into `body`), then `body`.
    fn with_seek_head(body: &[Vec<u8>], seek_to: usize) -> Vec<u8> {
        // The SeekHead's size does not depend on the position: a 4-byte SeekPosition.
        let seek_head_len = el(
            &[0x11, 0x4D, 0x9B, 0x74],
            &el(
                &[0x4D, 0xBB],
                &[el(&[0x53, 0xAB], &[0; 4]), el(&[0x53, 0xAC], &[0; 4])].concat(),
            ),
        )
        .len();
        let position = seek_head_len + body.iter().take(seek_to).map(Vec::len).sum::<usize>();
        let seek_head = el(
            &[0x11, 0x4D, 0x9B, 0x74],
            &el(
                &[0x4D, 0xBB],
                &[
                    el(&[0x53, 0xAB], &[0x10, 0x43, 0xA7, 0x70]),
                    el(&[0x53, 0xAC], &u32::try_from(position).expect("small").to_be_bytes()),
                ]
                .concat(),
            ),
        );
        let segment = [vec![seek_head], body.to_vec()].concat().concat();
        [ebml(b"matroska"), el(&[0x18, 0x53, 0x80, 0x67], &segment)].concat()
    }

    /// Every `Chapters` element before the first cluster is read where the scan meets it; a `Chapters` the
    /// `SeekHead` names behind the clusters is read only when none was before (`matroska_execute_seekhead`: one level-1
    /// entry per id, skipped once parsed).
    #[test]
    fn probe_reads_chapters_as_matroskadec_does_before_and_after_the_first_cluster() {
        let info = el(&[0x15, 0x49, 0xA9, 0x66], &[]);
        let tracks = el(&[0x16, 0x54, 0xAE, 0x6B], &video_track());
        let cluster = el(&[0x1F, 0x43, 0xB6, 0x75], &uint_el(&[0xE7], 0));
        let ids = |data: &[u8]| -> Vec<i64> {
            let result = probe_detailed(&mut SliceSource::new(data)).expect("valid");
            result.probe.chapters.iter().map(|c| c.id).collect()
        };
        // Two before the cluster: both (FFmpeg logs "Duplicate element" and parses the second too).
        let both = with_seek_head(
            &[
                info.clone(),
                tracks.clone(),
                chapters_el(1, 0),
                chapters_el(2, 10),
                cluster.clone(),
            ],
            2,
        );
        assert_eq!(ids(&both), [1, 2]);
        // One before, one behind the clusters named by the SeekHead: only the first.
        let behind = with_seek_head(
            &[
                info.clone(),
                tracks.clone(),
                chapters_el(1, 0),
                cluster.clone(),
                chapters_el(2, 10),
            ],
            4,
        );
        assert_eq!(ids(&behind), [1]);
        // None before: the one the SeekHead names.
        let only_behind = with_seek_head(&[info, tracks, cluster, chapters_el(2, 10)], 3);
        assert_eq!(ids(&only_behind), [2]);
    }

    /// A fixture, 80 empty `Chapters` before the first cluster, probes with no chapters (as the
    /// reference ffprobe prints) and the chapter list complete.
    #[test]
    fn probe_many_empty_chapters_before_the_first_cluster_gives_no_chapters() {
        let data = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/mkv_empty_chapters.mkv"
        ))
        .expect("fixture");
        let result = probe_detailed(&mut SliceSource::new(&data)).expect("valid");
        assert!(result.probe.chapters.is_empty());
        assert!(result.probe.chapters_complete);
    }

    #[test]
    fn hertz_and_layouts() {
        assert_eq!(hertz(48000.0), Some(48000));
        assert_eq!(
            (hertz(0.0), hertz(-1.0), hertz(f64::NAN), hertz(1e12)),
            (None, None, None, None)
        );
        assert_eq!(layout_name("aac", 6), Some("5.1"));
        assert_eq!(layout_name("ac3", 6), Some("5.1(side)"));
        assert_eq!(layout_name("vorbis", 3), Some("3.0"));
        assert_eq!(layout_name("vorbis", 4), Some("quad"));
        assert_eq!(layout_name("aac", 9), None);
    }

    /// the counts derived from libavformat/demux.c, checked against the reference for depths 0–2.
    #[test]
    fn packets_until_start_known_follows_the_decode_delay_guess() {
        assert_eq!(packets_until_start_known(0), Some(8));
        assert_eq!(packets_until_start_known(1), Some(3));
        assert_eq!(packets_until_start_known(2), Some(4));
        assert_eq!(packets_until_start_known(3), None, "not measured");
        assert_eq!(packets_until_start_known(16), None);
    }

    /// Matroska_extra for Opus tests both sides of video_has_duration:
    /// - video_has_duration = false: returns Some(StreamExtra) with SAMPLE_FMT "fltp" and rounded padding.
    /// - video_has_duration = true: returns None (falls back to ffprobe).
    #[test]
    fn matroska_extra_opus_video_has_duration_rule_both_sides() {
        let data =
            std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/h264_opus.mkv")).expect("fixture");
        let result = probe_detailed(&mut SliceSource::new(&data)).expect("valid");
        let track = &result.tracks[1];
        let info = &result.probe.streams[1];

        // Side 1: video_has_duration = false -> Some(StreamExtra)
        let extra = matroska_extra(info, track, 0, None, false).expect("served when !video_has_duration");
        assert_eq!(extra.sample_fmt, Some(crate::opus_head::SAMPLE_FMT));
        assert_eq!(extra.initial_padding, 312);

        // Side 2: video_has_duration = true -> None (left to ffprobe)
        assert!(
            matroska_extra(info, track, 0, None, true).is_none(),
            "refused when video_has_duration"
        );
    }

    /// Non-whole-sample CodecDelay (6.51 ms = 312.48 samples at 48 kHz) rounds to 312.
    #[test]
    fn matroska_extra_opus_non_whole_sample_codec_delay_rounds_to_nearest_sample() {
        let data = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/h264_opus_delay651.mkv"
        ))
        .expect("fixture");
        let result = probe_detailed(&mut SliceSource::new(&data)).expect("valid");
        let track = &result.tracks[1];
        assert_eq!(track.codec_delay_ns, 6_510_000, "6.51 ms = 312.48 samples");
        let info = &result.probe.streams[1];
        let extra = matroska_extra(info, track, 0, None, false).expect("served");
        assert_eq!(extra.initial_padding, 312);
    }

    const HDR10: &[u8] = include_bytes!("../../tests/fixtures/hdr/colour_hevc10_hdr10.mkv");
    const DIFFERS: &[u8] = include_bytes!("../../tests/fixtures/hdr/colour_hevc10_container_differs.mkv");

    /// The first video track of `data`.
    fn video_of(data: &[u8]) -> Result<VideoTrack> {
        let result = probe_detailed(&mut SliceSource::new(data))?;
        Ok(result.tracks[0].video.clone().expect("a video track"))
    }

    /// Overwrites the data of every element `id` that has a one-byte size field `size` (a fixture edit that keeps every
    /// size); `value` is written at the start of the data.
    fn patch(data: &mut [u8], id: [u8; 2], size: u8, value: &[u8]) {
        let mut found = false;
        for at in 0..data.len().saturating_sub(3) {
            if data[at..at + 3] == [id[0], id[1], size] {
                data[at + 3..at + 3 + value.len()].copy_from_slice(value);
                found = true;
            }
        }
        assert!(found, "element in fixture");
    }

    /// The Colour element's fields land in the signal and the side data.
    #[test]
    fn colour_element_fills_signal_and_side_data() {
        let video = video_of(HDR10).expect("valid");
        assert_eq!((video.signal.matrix, video.signal.color_range), (9, 1));
        assert_eq!((video.signal.primaries, video.signal.transfer), (2, 2));
        assert_eq!(
            video.signal.chroma_location,
            Some("left"),
            "the encoder wrote siting 1 and 2"
        );
        assert!(!video.has_side_data, "HDR metadata is read, not left to ffprobe");
        let light = video.hdr.content_light_level.expect("MaxCLL and MaxFALL");
        assert_eq!((light.max_content, light.max_average), (1000, 400));
        assert!(video.hdr.mastering_display.is_some());
    }

    /// Both sitings state the location, one alone does not (`mkv_parse_video_color`).
    #[test]
    fn chroma_siting_needs_both_directions() {
        let center = include_bytes!("../../tests/fixtures/hdr/colour_h264_siting.mkv");
        assert_eq!(video_of(center).expect("valid").signal.chroma_location, Some("center"));
        let top = include_bytes!("../../tests/fixtures/hdr/colour_hevc_siting.mkv");
        assert_eq!(video_of(top).expect("valid").signal.chroma_location, Some("top"));
        // ChromaSitingVert (55B8) to 0 (undetermined): no location.
        let mut data = center.to_vec();
        patch(&mut data, [0x55, 0xB8], 0x81, &[0]);
        assert_eq!(video_of(&data).expect("valid").signal.chroma_location, None);
    }

    /// Reserved numbers are skipped as FFmpeg skips them, an out-of-range range is ignored, a number ffprobe cannot
    /// name leaves the answer to ffprobe.
    #[test]
    fn reserved_and_unnamed_colour_numbers() {
        let mut data = DIFFERS.to_vec();
        patch(&mut data, [0x55, 0xB1], 0x81, &[3]); // MatrixCoefficients: reserved
        patch(&mut data, [0x55, 0xBB], 0x81, &[0]); // Primaries: reserved
        patch(&mut data, [0x55, 0xB9], 0x81, &[7]); // Range: above 2
        let video = video_of(&data).expect("valid");
        assert_eq!(
            (video.signal.matrix, video.signal.primaries, video.signal.color_range),
            (2, 2, 0)
        );
        assert!(!video.signal.unsupported);

        let mut data = DIFFERS.to_vec();
        patch(&mut data, [0x55, 0xBA], 0x81, &[100]); // TransferCharacteristics: no name
        assert!(video_of(&data).expect("valid").signal.unsupported);
    }

    /// A MasteringMetadata float of the wrong size is a malformed file, and a file cut inside the Colour element
    /// does not panic.
    #[test]
    fn malformed_mastering_metadata_is_an_error() {
        let mut data = HDR10.to_vec();
        // LuminanceMax (55D9) is an 8-byte float in this fixture; a 3-byte size is no float.
        let at = data.windows(3).position(|w| w == [0x55, 0xD9, 0x88]).expect("element");
        data[at + 2] = 0x83;
        assert!(video_of(&data).is_err());

        let colour = data.windows(2).position(|w| w == [0x55, 0xB0]).expect("Colour");
        for cut in [colour + 3, colour + 20, colour + 60, colour + 130] {
            let _ = probe_detailed(&mut SliceSource::new(&HDR10[..cut]));
        }
    }
}
