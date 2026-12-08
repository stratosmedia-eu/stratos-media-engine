// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The HLS run loop (PROBE-05b): packets from a [`PacketSource`] are cut into segments by the [`Segmenter`],
//! built by [`builder`](super::builder), written to a [`SegmentSink`], and listed in the media playlist of
//! [`crate::hls_playlist`]. One call is one run (`-start_number` and the timeline start with it; a seek restart is a
//! new run, R-18).
//!
//! Order of writes, as the reference muxer's: the init segment before the first media segment; each media segment as
//! soon as the next one starts (or the input ends); the playlist after every segment for `event`, once at the end for
//! `vod`. Packets of one segment are held as values only (their bytes are read when the segment is built), at most
//! [`MAX_INDEX_ENTRIES`] per segment.
//!
//! **Segment durations** (`#EXTINF`): the reference stream's packet durations summed per segment, where the reference
//! stream is the first mapped video stream, else the first mapped stream (the HLS muxer's `reference_stream_index`); a
//! packet without a duration counts the distance to the next one of that stream.

use super::builder::{
    BuildError, FragmentMode, MOVIE_TIMESCALE, RunTimeline, build_init_segment, build_segment, init_edit,
    init_edits_continuous,
};
use super::segmenter::{Decision, PacketInfo, Segmenter};
use super::session::{HlsConfig, Packet, PacketSource, PlaylistType, SegmentInfo, SegmentSink, segment_name};
use crate::fmp4::init::{Handler, TrackInit};
use crate::hls_playlist::{MediaPlaylist, PlaylistError, PlaylistKind, Segment, write_media_playlist};
use crate::limits::MAX_INDEX_ENTRIES;
use crate::malformed::Error;
use crate::probe::{Rational, TimeValue};
use crate::source::ByteSource;
use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::ops::ControlFlow;

/// `#EXT-X-VERSION` of an fMP4 playlist (R-02; the reference writes 7).
const FMP4_PLAYLIST_VERSION: u8 = 7;

/// Why a run stopped.
#[derive(Debug)]
pub enum RunError {
    /// The input is malformed or could not be read.
    Source(Error),
    /// A segment or the init segment could not be built.
    Build(BuildError),
    /// The playlist could not be written (a name the playlist rules refuse, too many segments).
    Playlist(PlaylistError),
    /// The sink failed to write.
    Sink(std::io::Error),
    /// The configuration cannot run: a fixed reason (no tracks, a pattern without `%d`, no packets).
    Invalid(&'static str),
}

impl fmt::Display for RunError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Source(e) => e.fmt(f),
            Self::Build(e) => e.fmt(f),
            Self::Playlist(e) => e.fmt(f),
            Self::Sink(e) => write!(f, "writing the output failed: {}", e.kind()),
            Self::Invalid(reason) => write!(f, "cannot run: {reason}"),
        }
    }
}

impl std::error::Error for RunError {}

impl From<Error> for RunError {
    fn from(value: Error) -> Self {
        Self::Source(value)
    }
}

impl From<BuildError> for RunError {
    fn from(value: BuildError) -> Self {
        Self::Build(value)
    }
}

impl From<PlaylistError> for RunError {
    fn from(value: PlaylistError) -> Self {
        Self::Playlist(value)
    }
}

/// One mapped output track of a run.
#[derive(Debug, Clone)]
pub struct RunTrack {
    /// The probe stream index the packets carry.
    pub stream: usize,
    /// The init segment's description of the track (its edit list is set by the run from the first packet).
    pub init: TrackInit,
    /// The time base of the stream's packet timestamps.
    pub time_base: Rational,
}

impl RunTrack {
    /// The run tracks for a packet source's init descriptions (`Mp4PacketSource::track_setups`): the packets'
    /// timestamps are in the track's media time scale, so the time base is `1/timescale`.
    pub fn from_setups(setups: &[(usize, TrackInit)]) -> Vec<Self> {
        setups
            .iter()
            .map(|(stream, init)| Self {
                stream: *stream,
                init: init.clone(),
                time_base: Rational {
                    num: 1,
                    den: u64::from(init.timescale),
                },
            })
            .collect()
    }
}

/// What a finished run produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunOutcome {
    /// The segments, in order.
    pub segments: Vec<SegmentInfo>,
    /// The final playlist text.
    pub playlist: String,
    /// The number of video packets written (FFmpeg's `frame=` for a copied video stream).
    pub video_packets: u64,
}

/// The file name a playlist lists for an output path: the part after the last `/` (the segments sit next to the
/// playlist, R-19), so `/transcodes/abc12.mp4` is listed as `abc12.mp4`.
pub(crate) fn listed_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// The state of one run between packets.
struct Run<'a> {
    config: &'a HlsConfig,
    tracks: &'a [RunTrack],
    reference: usize,
    timeline: RunTimeline,
    segments: Vec<SegmentInfo>,
    listed: Vec<Segment>,
    init_written: bool,
    /// The HLS muxer's `dpp` ("duration per packet", `hlsenc.c`): the duration of the reference stream's first packet of
    /// the run (`new_start` is set once, in `hls_mux_init`).
    dpp: Option<u64>,
}

impl Run<'_> {
    fn track(&self, stream: usize) -> Option<&RunTrack> {
        self.tracks.iter().find(|t| t.stream == stream)
    }

    /// The `#EXTINF` duration of `packets` ([`extinf_duration`] for the reference stream).
    fn duration(&self, packets: &[Packet], next: Option<&Packet>) -> TimeValue {
        let base = self
            .tracks
            .get(self.reference)
            .map_or(Rational { num: 1, den: 1 }, |t| t.time_base);
        let stream = self.tracks.get(self.reference).map_or(usize::MAX, |t| t.stream);
        extinf_duration(packets, next, stream, base, self.dpp)
    }

    fn write_init(&mut self, first_packets: &[Packet], sink: &mut dyn SegmentSink) -> Result<(), RunError> {
        let inits: Vec<TrackInit> = self
            .tracks
            .iter()
            .map(|t| {
                let mut init = t.init.clone();
                let own: Vec<&Packet> = first_packets.iter().filter(|p| p.stream == t.stream).collect();
                init.edits = match (self.timeline.mode(), own.first()) {
                    (FragmentMode::Discontinuous, Some(first)) => vec![init_edit(first)],
                    (FragmentMode::Continuous, _) => init_edits_continuous(&own, t.init.timescale, MOVIE_TIMESCALE),
                    _ => Vec::new(),
                };
                init
            })
            .collect();
        let bytes = build_init_segment(&inits)?;
        sink.write_init(&self.config.init_name, &bytes)
            .map_err(RunError::Sink)?;
        self.init_written = true;
        Ok(())
    }

    /// Builds and writes the segment `number` from `packets`, then the playlist when it is an event playlist.
    fn finish_segment(
        &mut self,
        input: &mut dyn ByteSource,
        number: u64,
        packets: &[Packet],
        next: Option<&Packet>,
        sink: &mut dyn SegmentSink,
    ) -> Result<(), RunError> {
        if !self.init_written {
            self.write_init(packets, sink)?;
        }
        let ids: Vec<(usize, u32)> = self.tracks.iter().map(|t| (t.stream, t.init.track_id)).collect();
        let sequence = u32::try_from(self.segments.len() + 1).map_err(|_| RunError::Invalid("too many segments"))?;
        let built = build_segment(input, sequence, &ids, &mut self.timeline, packets)?;
        let name = segment_name(&self.config.segment_pattern, number)
            .ok_or(RunError::Invalid("segment pattern without %d"))?;
        sink.write_segment(&name, &built.parts()).map_err(RunError::Sink)?;
        if self.dpp.is_none() {
            let stream = self.tracks.get(self.reference).map_or(usize::MAX, |t| t.stream);
            self.dpp = packets
                .iter()
                .find(|p| p.stream == stream)
                .map(|p| u64::from(p.duration));
        }
        let duration = self.duration(packets, next);
        self.listed.push(Segment::new(
            format!("{}{}", self.config.base_url, listed_name(&name)),
            duration.in_units(1_000_000).unwrap_or(u64::MAX),
        ));
        self.segments.push(SegmentInfo { number, duration });
        if self.config.playlist_type == PlaylistType::Event {
            let text = self.playlist(false)?;
            sink.write_playlist(&text).map_err(RunError::Sink)?;
        }
        Ok(())
    }

    fn playlist(&self, ended: bool) -> Result<String, RunError> {
        let playlist = MediaPlaylist {
            version: FMP4_PLAYLIST_VERSION,
            target_duration: None,
            media_sequence: self.config.start_number,
            kind: match self.config.playlist_type {
                PlaylistType::Vod => PlaylistKind::Vod,
                PlaylistType::Event => PlaylistKind::Event,
            },
            map: Some(listed_name(&self.config.init_name).to_owned()),
            segments: self.listed.clone(),
            ended,
        };
        Ok(write_media_playlist(&playlist)?)
    }
}

/// The `#EXTINF` duration of a segment's `packets`: the reference `stream`'s durations (a zero duration takes the
/// distance to the next packet of the stream), exact in that stream's time base `base`; `dpp` is the HLS muxer's
/// duration of the run's first reference packet, once a segment has been written.
pub(crate) fn extinf_duration(
    packets: &[Packet],
    next: Option<&Packet>,
    stream: usize,
    base: Rational,
    dpp: Option<u64>,
) -> TimeValue {
    let own: Vec<&Packet> = packets.iter().filter(|p| p.stream == stream).collect();
    // A segment that another follows lasts from its first reference packet's pts to the next segment's (`hlsenc.c`,
    // `cur_duration = pkt->pts - vs->end_pts` when the segment is closed); only the last one is the sum of the
    // packets' durations (`vs->duration + vs->dpp`). The two agree when the durations are exact, not when they are
    // whole milliseconds of a 23.976 fps video.
    if let (Some(first), Some(next)) = (own.first(), next.filter(|n| n.stream == stream)) {
        let start = first.pts.unwrap_or(first.dts);
        let end = next.pts.unwrap_or(next.dts);
        if let Ok(ticks) = u64::try_from(end.saturating_sub(start)) {
            return TimeValue { ticks, time_base: base };
        }
    }
    // The last one is `duration + dpp` at the trailer: `duration` restarts at 0 at the cut and adds the durations of
    // the packets after the segment's first, `dpp` is the run's first packet's duration. They differ from the plain
    // sum when the segment's first packet is not as long as the run's first, e.g. a last segment of one 1016-sample
    // AAC frame at 44.1 kHz is listed as 1024.
    let mut ticks = 0u64;
    for (i, packet) in own.iter().enumerate() {
        if i == 0
            && let Some(dpp) = dpp
        {
            ticks = dpp;
            continue;
        }
        let duration = match (packet.duration, own.get(i + 1)) {
            (0, Some(next)) => u64::try_from(next.dts.saturating_sub(packet.dts)).unwrap_or(0),
            (d, _) => u64::from(d),
        };
        ticks = ticks.saturating_add(duration);
    }
    TimeValue { ticks, time_base: base }
}

/// `value · from / to` rounded to nearest, halves away from zero (`av_rescale_q`'s default), in `i128`.
pub(crate) fn rescale_nearest(value: i128, from_num: i128, from_den: i128, to_num: i128, to_den: i128) -> i128 {
    let (num, den) = (value * from_num * to_den, from_den * to_num);
    let (num, den) = if den < 0 { (-num, -den) } else { (num, den) };
    let half = den / 2;
    if num >= 0 {
        (num + half) / den
    } else {
        -((-num + half) / den)
    }
}

/// The timestamp shifts of a run, known once the first packet of every mapped track has been read (the muxer decides at
/// its first write, when every stream has a packet queued): `-output_ts_offset` for every packet, and for the default
/// `-avoid_negative_ts` (`mux.c`, `handle_avoid_negative_ts`) the earliest of the first timestamps, when negative,
/// moved to zero for every track (rounded up in the track's time scale).
struct Start<'a> {
    config: &'a HlsConfig,
    tracks: &'a [RunTrack],
    pending: VecDeque<Packet>,
    shifts: HashMap<usize, i64>,
    decided: bool,
}

impl<'a> Start<'a> {
    fn new(config: &'a HlsConfig, tracks: &'a [RunTrack]) -> Self {
        Self {
            config,
            tracks,
            pending: VecDeque::new(),
            shifts: HashMap::new(),
            decided: config.output_ts_offset_us == 0 && !config.make_non_negative,
        }
    }

    fn decide(&mut self) {
        self.decided = true;
        let scale = |t: &RunTrack| i128::from(t.init.timescale.max(1));
        let offset =
            |t: &RunTrack| rescale_nearest(i128::from(self.config.output_ts_offset_us), 1, 1_000_000, 1, scale(t));
        // The earliest first decode time (with the offset) over the mapped tracks, as an exact fraction of a second.
        let mut earliest: Option<(i128, i128)> = None; // (ticks, time scale)
        for track in self.tracks {
            let Some(first) = self.pending.iter().find(|p| p.stream == track.stream) else {
                continue;
            };
            let ticks = i128::from(first.dts) + offset(track);
            let better = earliest.is_none_or(|(e, es)| ticks * es < e * scale(track));
            if better {
                earliest = Some((ticks, scale(track)));
            }
        }
        for track in self.tracks {
            let mut shift = offset(track);
            if self.config.make_non_negative
                && let Some((ticks, es)) = earliest
                && ticks < 0
            {
                // ceil(−ticks · scale / es)
                let up = ((-ticks) * scale(track) + es - 1) / es;
                shift += up;
            }
            self.shifts.insert(
                track.stream,
                i64::try_from(shift).unwrap_or(if shift < 0 { i64::MIN } else { i64::MAX }),
            );
        }
    }

    /// The next packet with its stream's shift applied.
    fn next(&mut self, packets: &mut dyn PacketSource) -> crate::malformed::Result<Option<Packet>> {
        if !self.decided {
            let mut seen = std::collections::HashSet::new();
            while seen.len() < self.tracks.len() {
                let Some(packet) = packets.next_packet()? else {
                    break;
                };
                if self.tracks.iter().any(|t| t.stream == packet.stream) {
                    seen.insert(packet.stream);
                }
                self.pending.push_back(packet);
            }
            self.decide();
        }
        let packet = match self.pending.pop_front() {
            Some(packet) => Some(packet),
            None => packets.next_packet()?,
        };
        Ok(packet.map(|mut p| {
            let shift = self.shifts.get(&p.stream).copied().unwrap_or(0);
            p.dts = p.dts.saturating_add(shift);
            p.pts = p.pts.map(|pts| pts.saturating_add(shift));
            p
        }))
    }
}

/// Runs one HLS remux: every packet of `packets` (which reads `input`) for the mapped `tracks` into segments, the init
/// segment and the playlist, all written to `sink`.
///
/// # Errors
///
/// [`RunError::Invalid`] for no tracks, a pattern without `%d`, an input without packets or a segment above the
/// packet limit; the source's, builder's, playlist's and sink's errors as they come. Output already written stays as it
/// is (SME deletes nothing, security.md).
pub fn run_hls(
    input: &mut dyn ByteSource,
    packets: &mut dyn PacketSource,
    tracks: &[RunTrack],
    config: &HlsConfig,
    sink: &mut dyn SegmentSink,
) -> Result<RunOutcome, RunError> {
    run_hls_with_listener(input, packets, tracks, config, sink, &mut |_| Ok(()))
}

/// Runs an HLS session and notifies `listener` of the count of video packets processed so far.
pub fn run_hls_with_listener(
    input: &mut dyn ByteSource,
    packets: &mut dyn PacketSource,
    tracks: &[RunTrack],
    config: &HlsConfig,
    sink: &mut dyn SegmentSink,
    listener: &mut dyn FnMut(u64) -> Result<(), RunError>,
) -> Result<RunOutcome, RunError> {
    run_hls_resumable(input, packets, tracks, config, sink, listener, &mut Resume::default())
}

/// What a run that stopped part-way has written and where a new run could take over.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Resume {
    /// The segments written completely, in order, as the playlist lists them.
    pub listed: Vec<Segment>,
    /// The first video packet of the segment in progress (its timestamp in micro-seconds): the key frame the segment
    /// starts at, when that segment has one; `None` when it has none yet (or the run has no video).
    pub next_start_us: Option<i64>,
    /// The origin for a TS restart seek, including FFmpeg’s decode-time bias.
    pub ts_seek_origin_us: Option<i64>,
}

/// [`run_hls_with_listener`] that keeps in `resume` what it wrote, so a caller can take over after an error.
///
/// # Errors
///
/// As [`run_hls_with_listener`].
pub fn run_hls_resumable(
    input: &mut dyn ByteSource,
    packets: &mut dyn PacketSource,
    tracks: &[RunTrack],
    config: &HlsConfig,
    sink: &mut dyn SegmentSink,
    listener: &mut dyn FnMut(u64) -> Result<(), RunError>,
    resume: &mut Resume,
) -> Result<RunOutcome, RunError> {
    run_hls_controlled(
        input,
        packets,
        tracks,
        config,
        sink,
        &mut |count, _, _| listener(count).map(ControlFlow::Continue),
        resume,
    )
}

/// Observes the pending HLS packet, the video count including that packet, and its decode time base.
pub type PacketListener<'a> = dyn FnMut(u64, Packet, Rational) -> Result<ControlFlow<()>, RunError> + 'a;

/// Runs HLS with an observer that can stop before the current packet. A stop writes the ordinary HLS trailer.
///
/// # Errors
///
/// As [`run_hls_with_listener`].
pub fn run_hls_controlled(
    input: &mut dyn ByteSource,
    packets: &mut dyn PacketSource,
    tracks: &[RunTrack],
    config: &HlsConfig,
    sink: &mut dyn SegmentSink,
    listener: &mut PacketListener<'_>,
    resume: &mut Resume,
) -> Result<RunOutcome, RunError> {
    if tracks.is_empty() {
        return Err(RunError::Invalid("no tracks mapped"));
    }
    // The playlist's checks run on every listed name; checking the first one here refuses a pattern before any output
    // exists (the numbers only add digits).
    match segment_name(&config.segment_pattern, 0) {
        None => return Err(RunError::Invalid("segment pattern without %d")),
        Some(first) if crate::hls_playlist::check_uri(listed_name(&first)).is_err() => {
            return Err(RunError::Invalid("a segment name the playlist cannot list"));
        }
        Some(_) => {}
    }
    let is_video: HashMap<usize, bool> = tracks
        .iter()
        .map(|t| (t.stream, matches!(t.init.handler, Handler::Video)))
        .collect();
    let has_video = is_video.values().any(|&v| v);
    let reference = tracks
        .iter()
        .position(|t| matches!(t.init.handler, Handler::Video))
        .unwrap_or(0);
    let mut run = Run {
        config,
        tracks,
        reference,
        timeline: match config.fragment_mode {
            FragmentMode::Discontinuous => RunTimeline::new(),
            FragmentMode::Continuous => {
                RunTimeline::continuous(&tracks.iter().map(|t| (t.stream, t.init.timescale)).collect::<Vec<_>>())
            }
        },
        segments: Vec::new(),
        listed: Vec::new(),
        init_written: false,
        dpp: None,
    };
    let mut segmenter = Segmenter::new(config.hls_time_us, config.start_number, has_video);
    let mut current: Vec<Packet> = Vec::new();
    let mut video_packets = 0u64;
    let mut start = Start::new(config, tracks);
    while let Some(packet) = start.next(packets)? {
        let Some(track) = run.track(packet.stream) else {
            continue; // a stream that is not mapped
        };
        let info = PacketInfo {
            is_video: is_video.get(&packet.stream).copied().unwrap_or(false),
            keyframe: packet.keyframe,
            pts: packet.pts,
            time_base: track.time_base,
        };
        let next_count = video_packets + u64::from(info.is_video);
        if listener(next_count, packet, track.time_base)?.is_break() {
            break;
        }
        video_packets = next_count;
        if let Decision::Cut { finished } = segmenter.push(&info) {
            run.finish_segment(input, finished, &current, Some(&packet), sink)?;
            resume.listed.extend(run.listed.last().cloned());
            resume.next_start_us = None;
            current.clear();
        }
        if info.is_video && resume.next_start_us.is_none() {
            let ticks = i128::from(if resume.ts_seek_origin_us.is_some() {
                packet.dts
            } else {
                info.pts.unwrap_or(packet.dts)
            });
            resume.next_start_us = i64::try_from(rescale_nearest(
                ticks,
                i128::from(info.time_base.num),
                i128::from(info.time_base.den),
                1,
                1_000_000,
            ))
            .ok();
        }
        if current.len() as u64 >= MAX_INDEX_ENTRIES {
            return Err(RunError::Invalid("more packets than the limit in one segment"));
        }
        current.push(packet);
    }
    if current.is_empty() {
        return Err(RunError::Invalid("no packets in the mapped streams"));
    }
    let last = segmenter.current_number();
    run.finish_segment(input, last, &current, None, sink)?;
    let playlist = run.playlist(true)?;
    sink.write_playlist(&playlist).map_err(RunError::Sink)?;
    Ok(RunOutcome {
        segments: run.segments,
        playlist,
        video_packets,
    })
}

/// A sink that keeps everything in memory (tests, and callers that hand the bytes on themselves).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct MemorySink {
    /// The init segment: name and bytes, once written.
    pub init: Option<(String, Vec<u8>)>,
    /// The media segments: name and bytes, in order.
    pub segments: Vec<(String, Vec<u8>)>,
    /// The playlist as last written, and how many times it was written.
    pub playlist: Option<String>,
    /// How many times the playlist was written.
    pub playlist_writes: usize,
}

impl SegmentSink for MemorySink {
    fn write_init(&mut self, name: &str, bytes: &[u8]) -> std::io::Result<()> {
        self.init = Some((name.to_owned(), bytes.to_vec()));
        Ok(())
    }

    fn write_segment(&mut self, name: &str, parts: &[&[u8]]) -> std::io::Result<()> {
        self.segments.push((name.to_owned(), parts.concat()));
        Ok(())
    }

    fn write_playlist(&mut self, text: &str) -> std::io::Result<()> {
        self.playlist = Some(text.to_owned());
        self.playlist_writes += 1;
        Ok(())
    }
}

/// A sink that writes files where FFmpeg's HLS muxer puts them (`hlsenc.c`, read for the rule): the init segment in
/// the playlist's folder (`-hls_fmp4_init_filename` is a name next to the playlist), the segments at the paths
/// `-hls_segment_filename` gives (relative ones against the working folder), the playlist at its output path. It
/// creates or replaces only those files and deletes nothing (security.md).
#[derive(Debug, Clone)]
pub struct FileSink {
    playlist_path: std::path::PathBuf,
}

impl FileSink {
    /// A sink writing the playlist to `playlist_path` (the command's output, `index.m3u8`).
    pub fn new(playlist_path: impl Into<std::path::PathBuf>) -> Self {
        Self {
            playlist_path: playlist_path.into(),
        }
    }

    /// The init segment's path: `name` in the playlist's folder.
    fn init_path(&self, name: &str) -> std::path::PathBuf {
        match self.playlist_path.parent() {
            Some(dir) => dir.join(name),
            None => std::path::PathBuf::from(name),
        }
    }
}

impl SegmentSink for FileSink {
    fn write_init(&mut self, name: &str, bytes: &[u8]) -> std::io::Result<()> {
        std::fs::write(self.init_path(name), bytes)
    }

    fn write_segment(&mut self, name: &str, parts: &[&[u8]]) -> std::io::Result<()> {
        use std::io::Write;
        // A pattern given as `file:<name>` without a folder keeps its `file:` for the playlist (the reference lists it so);
        // the file itself is `<name>` in the working folder.
        let path = name.strip_prefix("file:").unwrap_or(name);
        let mut file = std::io::BufWriter::new(std::fs::File::create(path)?);
        for part in parts {
            file.write_all(part)?;
        }
        file.flush()
    }

    fn write_playlist(&mut self, text: &str) -> std::io::Result<()> {
        std::fs::write(&self.playlist_path, text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listed_name_is_the_last_path_step() {
        assert_eq!(listed_name("/t/abc12.mp4"), "abc12.mp4");
        assert_eq!(listed_name("seg0.mp4"), "seg0.mp4");
    }

    #[test]
    fn file_sink_puts_the_init_segment_next_to_the_playlist() {
        let sink = FileSink::new("/out/index.m3u8");
        assert_eq!(sink.init_path("init.mp4"), std::path::PathBuf::from("/out/init.mp4"));
        assert_eq!(
            FileSink::new("index.m3u8").init_path("i.mp4"),
            std::path::PathBuf::from("i.mp4")
        );
    }
}
