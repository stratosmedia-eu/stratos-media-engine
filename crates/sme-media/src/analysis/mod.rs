// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2000, 2001, 2002 Fabrice Bellard
// Copyright (c) Stratos Contributors. Modified: the analysis loop ported to Rust over a packet trait, TS-01, 2026-11-19.
// Derived from: ffmpeg/libavformat/demux.c @ 1041abdc962f

//! The stream analysis core (TS-01, design A7): the loop of `avformat_find_stream_info` (`demux.c:2617`) over packets
//! a format hands in through [`PacketSource`], with its limits ([`limits`]) and its stop rules in the order of A7 §1.2,
//! and the timing estimates that follow it ([`timings`]).
//!
//! **What the loop does.** Before every packet it checks, in this order: (1) every stream "done" (codec parameters
//! known, enough frames for the frame-rate guess, frame-delay evidence, a first DTS or `max_ts_probe` packets) →
//! [`Stop::AllInfo`] unless the format has no header; (2) `read_size >= probesize` → [`Stop::Probesize`]; then it reads
//! a packet, (3) none left → [`Stop::Eof`]; (4) after the packet, the analysed time of its stream reaching the limit →
//! [`Stop::AnalyzeDuration`]. The per-packet updates (`demux.c:2830-2953`) keep the reference's order: `read_size`,
//! the DTS checks, the analysed time, then the frame count.
//!
//! **What it does not do.** Nothing format-specific lives here: the format's packet source says what its streams are,
//! whether a packet carries a decode time, and when the codec parameters are known (what the reference learns from
//! its decoders, A7 §3.2). The frame-rate guess of video streams (`ff_rfps_*`, [`crate::rfps`]) and the PTS end scan
//! of MPEG-TS/PS are the next formats' work (A7 §3.3, cards TS-03 to TS-06); the loop already keeps the per-stream
//! counts they read.
//!
//! **Hostile input.** The loop advances one packet per iteration and stops at the latest when `read_size` reaches
//! the requested `probesize` or after [`MAX_PACKETS`]; all arithmetic on packet
//! values is checked or saturating, and a stream index out of range is a malformed result, never a panic.

pub mod limits;
pub mod timings;

use crate::malformed::{Error, Malformed, Result};
use crate::probe::StreamKind;

/// Packets the loop takes at most, whatever their sizes say: a hostile source of empty packets would otherwise never
/// reach `probesize`. The reference has no such cap; real files stop long before it (raw audio after 50 packets, TS
/// after a few hundred, A7 §2), so a source that reaches it is refused rather than answered.
pub const MAX_PACKETS: u64 = 1_000_000;

/// What a format says about one of its streams before the loop starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamSetup {
    /// The stream's media type.
    pub kind: StreamKind,
    /// The stream's time base as `(num, den)`, both greater than zero.
    pub time_base: (i64, i64),
    /// `need_parsing == AVSTREAM_PARSE_FULL_RAW`: raw audio files, whose packets wait for a first DTS even when the
    /// format has no timestamps (`demux.c:2770`).
    pub full_raw: bool,
    /// `AV_DISPOSITION_ATTACHED_PIC`: a cover picture, whose bytes are not counted and which needs one frame.
    pub attached_pic: bool,
    /// Both `r_frame_rate` and `avg_frame_rate` are known before the loop (a video stream without them waits for the
    /// frame-rate guess's frames, `demux.c:2756-2760`).
    pub frame_rates_known: bool,
    /// `fps_analyze_framecount` for this stream (`demux.c:2736-2751`): [`limits::FPS_FRAMES`], doubled for a coarse
    /// time base, 0 for a reliable one; the format decides since only it knows the codec.
    pub fps_frames: u64,
    /// `avg_frame_rate` as `(num, den)` when the format states one; it raises the analysed time (`demux.c:2880-2881`).
    pub avg_frame_rate: Option<(i64, i64)>,
}

/// One packet after the parser, as the reference's loop sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Packet {
    /// Index into [`PacketSource::streams`].
    pub stream: usize,
    /// The packet's size in bytes (`pkt->size`).
    pub size: u64,
    /// The decode time in the stream's time base, when `compute_pkt_fields` gives one.
    pub dts: Option<i64>,
    /// The presentation time in the stream's time base.
    pub pts: Option<i64>,
    /// The packet's duration in the stream's time base (0 when unknown).
    pub duration: i64,
    /// Whether the stream's codec parameters are known once this packet is through (`has_codec_parameters` after
    /// `try_decode_frame`): what the format's header parsers give in place of the reference's decoder.
    pub params_known: bool,
}

/// A format's packets, after its parser, for the analysis loop.
pub trait PacketSource {
    /// The format's short name (`iformat->name`), which picks the per-stream analyze limit.
    fn format_name(&self) -> &'static str;
    /// `AVFMT_NOTIMESTAMPS`: the format has no timestamps of its own.
    fn no_timestamps(&self) -> bool;
    /// `AVFMTCTX_NOHEADER`: streams appear with packets, so "all info found" cannot stop the loop.
    fn no_header(&self) -> bool;
    /// The streams the header declared.
    fn streams(&self) -> &[StreamSetup];
    /// The next packet, or `None` at the end of the input.
    ///
    /// # Errors
    ///
    /// The format's own errors (I/O, malformed data); the loop passes them on.
    fn next_packet(&mut self) -> Result<Option<Packet>>;
}

/// Why the loop stopped (the reference's debug line).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    /// "All info found" (`demux.c:2785`).
    AllInfo,
    /// "Probe buffer size limit of … bytes reached" (`demux.c:2793`).
    Probesize,
    /// The input ended (`demux.c:2814-2818`).
    Eof,
    /// "max_analyze_duration … reached" for this stream (`demux.c:2904`).
    AnalyzeDuration {
        /// The stream whose analysed time reached the limit.
        stream: usize,
    },
}

/// The reference's per-stream analysis state (`FFStreamInfo` and the counters of `FFStream` the loop reads).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StreamState {
    /// `codec_info_nb_frames`: packets of this stream the loop handled.
    pub frames: u64,
    /// `first_dts`: the first decode time a packet gave.
    pub first_dts: Option<i64>,
    /// `fps_first_dts` and its frame index.
    pub fps_first_dts: Option<(i64, u64)>,
    /// `fps_last_dts` and its frame index.
    pub fps_last_dts: Option<(i64, u64)>,
    /// `codec_info_duration`: summed packet durations from the second packet on.
    pub codec_info_duration: i64,
    /// `codec_info_duration_fields`.
    pub codec_info_duration_fields: i64,
    /// `has_codec_parameters` as of the last packet.
    pub params_known: bool,
    /// `frame_delay_evidence`: a video packet whose DTS and PTS differ.
    pub frame_delay_evidence: bool,
    /// `duration_count`: the number of positive DTS intervals used by the frame-rate counter.
    pub duration_count: u64,
    rfps_last_dts: Option<i64>,
    rfps_duration_sum: i64,
}

/// What the loop ends with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Analysis {
    /// Why it stopped.
    pub stop: Stop,
    /// `read_size`: packet bytes counted (attached pictures excluded).
    pub read_size: u64,
    /// Packets taken from the source.
    pub packets: u64,
    /// One state per stream, in the source's order.
    pub streams: Vec<StreamState>,
}

/// Runs the analysis loop over `source` with the default limits.
///
/// # Errors
///
/// The source's errors; a packet naming a stream the source did not declare, a time base that is not positive, or a
/// source that hands over more than [`MAX_PACKETS`] packets is malformed.
pub fn run(source: &mut dyn PacketSource) -> Result<Analysis> {
    run_with_budget(source, limits::Budget::default())
}

/// Runs the analysis loop with the given byte and time limits.
///
/// # Errors
///
/// As [`run`]. An invalid budget is unsupported.
pub fn run_with_budget(source: &mut dyn PacketSource, budget: limits::Budget) -> Result<Analysis> {
    if budget.probesize < limits::MIN_PROBESIZE || budget.analyzeduration < 0 {
        return Err(Error::Unsupported("invalid -probesize or -analyzeduration"));
    }
    let setups: Vec<StreamSetup> = source.streams().to_vec();
    if setups.iter().any(|s| s.time_base.0 <= 0 || s.time_base.1 <= 0) {
        return Err(Error::Malformed(Malformed::new(
            0,
            "a stream time base that is not positive",
        )));
    }
    // `demux.c:2636–2646`: an explicit duration overrides all three defaults.
    let (analyze_limit, stream_limit, subtitle_limit) = match budget.analyzeduration {
        0 => (
            limits::ANALYZE_US,
            limits::stream_analyze_us(source.format_name()),
            limits::SUBTITLE_ANALYZE_US,
        ),
        duration => (duration, duration, duration),
    };
    let no_timestamps = source.no_timestamps();
    let no_header = source.no_header();
    let mut streams = vec![StreamState::default(); setups.len()];
    let mut read_size = 0u64;
    let mut packets = 0u64;
    let stop = loop {
        // (1) Every stream done (demux.c:2733-2776).
        let all_done = setups
            .iter()
            .zip(&streams)
            .all(|(setup, state)| stream_done(setup, state, no_timestamps));
        if all_done && !no_header {
            break Stop::AllInfo;
        }
        // (2) Too many bytes (demux.c:2790).
        if read_size >= budget.probesize {
            break Stop::Probesize;
        }
        // (3) End of input (demux.c:2814).
        let Some(packet) = source.next_packet()? else {
            break Stop::Eof;
        };
        packets += 1;
        if packets > MAX_PACKETS {
            return Err(Error::Unsupported("more packets than the analysis takes"));
        }
        let (Some(setup), Some(state)) = (setups.get(packet.stream), streams.get_mut(packet.stream)) else {
            return Err(Error::Malformed(Malformed::new(
                0,
                "a packet of a stream the format did not declare",
            )));
        };
        if !setup.attached_pic {
            read_size = read_size.saturating_add(packet.size);
        }
        if state.first_dts.is_none() {
            state.first_dts = packet.dts;
        }
        update_fps_dts(state, packet.dts);
        // (4) The analysed time (demux.c:2876-2911).
        if state.frames > 1 {
            let limit = if all_done {
                analyze_limit
            } else if setup.kind == StreamKind::Subtitle {
                subtitle_limit
            } else {
                stream_limit
            };
            if analysed_us(setup, state) >= limit {
                break Stop::AnalyzeDuration { stream: packet.stream };
            }
            if packet.duration > 0 {
                if let Some(sum) = state.codec_info_duration.checked_add(packet.duration) {
                    state.codec_info_duration = sum;
                    state.codec_info_duration_fields = state.codec_info_duration_fields.saturating_add(2);
                }
            }
        }
        if setup.kind == StreamKind::Video {
            count_frame_intervals(state, packet.dts);
            if matches!((packet.dts, packet.pts), (Some(dts), Some(pts)) if dts != pts) {
                state.frame_delay_evidence = true;
            }
        }
        state.params_known = packet.params_known;
        state.frames += 1;
    };
    Ok(Analysis {
        stop,
        read_size,
        packets,
        streams,
    })
}

/// One stream's part of the "all info found" test (`demux.c:2733-2776`).
fn stream_done(setup: &StreamSetup, state: &StreamState, no_timestamps: bool) -> bool {
    if !state.params_known {
        return false;
    }
    let fps_frames = if setup.attached_pic { 0 } else { setup.fps_frames };
    let count = if no_timestamps {
        u64::try_from(state.codec_info_duration_fields / 2).unwrap_or(0)
    } else {
        state.duration_count
    };
    if setup.kind == StreamKind::Video && !setup.frame_rates_known && count < fps_frames {
        return false;
    }
    if state.frame_delay_evidence && count < 2 {
        return false;
    }
    let ts_probe = if setup.attached_pic { 1 } else { limits::MAX_TS_PROBE };
    let waits_for_dts = state.first_dts.is_none()
        && (!no_timestamps || setup.full_raw)
        && state.frames < ts_probe
        && matches!(setup.kind, StreamKind::Video | StreamKind::Audio);
    !waits_for_dts
}

/// Records the DTS interval used by `ff_rfps_add_frame` (`demux.c:2336–2368,2391–2392`).
fn count_frame_intervals(state: &mut StreamState, dts: Option<i64>) {
    let Some(dts) = dts else { return };
    let previous = state.rfps_last_dts.replace(dts);
    if let Some(duration) = previous.and_then(|last| dts.checked_sub(last))
        && (1..i64::MAX).contains(&duration)
        && let Some(sum) = state.rfps_duration_sum.checked_add(duration)
    {
        state.rfps_duration_sum = sum;
        state.duration_count += 1;
    }
}

/// The non-increasing and discontinuous DTS checks and the stored DTS values (`demux.c:2846-2875`).
fn update_fps_dts(state: &mut StreamState, dts: Option<i64>) {
    let Some(dts) = dts else { return };
    if state.frames <= 1 {
        return;
    }
    if let Some((last, _)) = state.fps_last_dts {
        if last >= dts {
            state.fps_first_dts = None;
            state.fps_last_dts = None;
        }
    }
    if let (Some((first, first_idx)), Some((last, last_idx))) = (state.fps_first_dts, state.fps_last_dts) {
        if last_idx > first_idx {
            // (dts - last) / 1000 > (last - first) / (last_idx - first_idx). The reference computes in uint64_t; both
            // differences are non-negative here (a non-increasing DTS was reset above and the stored ones increase), so
            // i128 gives the same quotients without wrapping.
            let step = (i128::from(dts) - i128::from(last)) / 1000;
            let mean = (i128::from(last) - i128::from(first)) / i128::from(last_idx - first_idx);
            if step > mean {
                state.fps_first_dts = None;
                state.fps_last_dts = None;
            }
        }
    }
    if state.fps_first_dts.is_none() {
        state.fps_first_dts = Some((dts, state.frames));
    }
    state.fps_last_dts = Some((dts, state.frames));
}

/// The analysed time `t` of a stream in microseconds (`demux.c:2876-2898`).
fn analysed_us(setup: &StreamSetup, state: &StreamState) -> i64 {
    let (num, den) = setup.time_base;
    let mut t = timings::rescale_q(state.codec_info_duration, (num, den), (1, limits::TIME_BASE_US));
    if let Some((rate_num, rate_den)) = setup.avg_frame_rate.filter(|(n, d)| *n > 0 && *d > 0) {
        let frames = i64::try_from(state.frames).unwrap_or(i64::MAX);
        t = t.max(timings::rescale_q(
            frames,
            (rate_den, rate_num),
            (1, limits::TIME_BASE_US),
        ));
    }
    if t == 0 && state.frames > limits::DTS_SPAN_FRAMES {
        if let (Some((first, _)), Some((last, _))) = (state.fps_first_dts, state.fps_last_dts) {
            t = t.max(timings::rescale_q(
                last.saturating_sub(first),
                (num, den),
                (1, limits::TIME_BASE_US),
            ));
        }
    }
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A scripted source: one audio stream of raw packets.
    struct Script {
        setups: Vec<StreamSetup>,
        packets: std::vec::IntoIter<Packet>,
        no_header: bool,
    }

    impl PacketSource for Script {
        fn format_name(&self) -> &'static str {
            "test"
        }
        fn no_timestamps(&self) -> bool {
            false
        }
        fn no_header(&self) -> bool {
            self.no_header
        }
        fn streams(&self) -> &[StreamSetup] {
            &self.setups
        }
        fn next_packet(&mut self) -> Result<Option<Packet>> {
            Ok(self.packets.next())
        }
    }

    fn raw_audio() -> StreamSetup {
        StreamSetup {
            kind: StreamKind::Audio,
            time_base: (1, 90_000),
            full_raw: true,
            attached_pic: false,
            frame_rates_known: false,
            fps_frames: 0,
            avg_frame_rate: None,
        }
    }

    fn audio_packet(size: u64, duration: i64, dts: Option<i64>) -> Packet {
        Packet {
            stream: 0,
            size,
            dts,
            pts: dts,
            duration,
            params_known: true,
        }
    }

    fn script(packets: Vec<Packet>) -> Script {
        Script {
            setups: vec![raw_audio()],
            packets: packets.into_iter(),
            no_header: false,
        }
    }

    #[test]
    fn run_raw_audio_without_dts_stops_after_max_ts_probe_packets() {
        let mut source = script(vec![audio_packet(768, 2880, None); 200]);
        let analysis = run(&mut source).expect("runs");
        assert_eq!(analysis.stop, Stop::AllInfo);
        assert_eq!(analysis.packets, 50);
        assert_eq!(analysis.read_size, 50 * 768);
    }

    #[test]
    fn run_short_input_stops_at_eof() {
        let mut source = script(vec![audio_packet(768, 2880, None); 12]);
        let analysis = run(&mut source).expect("runs");
        assert_eq!(analysis.stop, Stop::Eof);
        assert_eq!(analysis.packets, 12);
    }

    #[test]
    fn run_first_dts_stops_after_one_packet() {
        let mut source = script(vec![audio_packet(768, 2880, Some(0)); 10]);
        let analysis = run(&mut source).expect("runs");
        assert_eq!(analysis.stop, Stop::AllInfo);
        assert_eq!(analysis.packets, 1);
    }

    #[test]
    fn run_long_packets_reach_the_analyze_duration_first() {
        // One-second packets: durations are summed from the third packet on, so the eighth sees 5 s, the limit.
        let mut source = script(vec![audio_packet(10, 90_000, None); 40]);
        let analysis = run(&mut source).expect("runs");
        assert_eq!(analysis.stop, Stop::AnalyzeDuration { stream: 0 });
        assert_eq!(analysis.packets, 8);
    }

    #[test]
    fn run_large_packets_reach_probesize() {
        let mut packets = vec![audio_packet(1_000_000, 1, None); 10];
        packets.iter_mut().for_each(|p| p.params_known = false);
        let mut source = script(packets);
        let analysis = run(&mut source).expect("runs");
        assert_eq!(analysis.stop, Stop::Probesize);
        assert_eq!(analysis.read_size, 5_000_000);
    }

    #[test]
    fn the_explicit_probe_budget_stops_packet_analysis() {
        let packets = vec![audio_packet(10, 90_000, None); 40];
        let mut bytes = script(packets.clone());
        let byte_budget = limits::Budget {
            probesize: 32,
            analyzeduration: 0,
        };
        let stopped = run_with_budget(&mut bytes, byte_budget).expect("byte budget");
        assert_eq!((stopped.stop, stopped.read_size), (Stop::Probesize, 40));

        let mut subtitles = script(packets);
        subtitles.no_header = true;
        subtitles.setups.first_mut().expect("track").kind = StreamKind::Subtitle;
        let time_budget = limits::Budget {
            analyzeduration: 2_000_000,
            ..limits::Budget::default()
        };
        let stopped = run_with_budget(&mut subtitles, time_budget).expect("duration budget");
        assert_eq!(
            (stopped.stop, stopped.packets),
            (Stop::AnalyzeDuration { stream: 0 }, 5)
        );
    }

    #[test]
    fn run_no_header_reads_to_the_end() {
        let mut source = script(vec![audio_packet(1, 1, Some(0)); 3]);
        source.no_header = true;
        assert_eq!(run(&mut source).expect("runs").stop, Stop::Eof);
    }

    #[test]
    fn run_unknown_stream_is_malformed() {
        let mut packet = audio_packet(1, 1, None);
        packet.stream = 3;
        let mut source = script(vec![packet]);
        assert!(matches!(run(&mut source), Err(Error::Malformed(_))));
    }

    #[test]
    fn reordered_video_reaches_the_completed_stream_duration_limit() {
        let packets = (0..20)
            .map(|index| Packet {
                pts: Some((index + 2) * 90_000),
                ..audio_packet(10, 90_000, Some(index * 90_000))
            })
            .collect();
        let mut source = script(packets);
        source.no_header = true;
        let video = source.setups.first_mut().expect("video setup");
        video.kind = StreamKind::Video;
        video.frame_rates_known = true;
        let analysis = run(&mut source).expect("analysis");
        assert_eq!(analysis.stop, Stop::AnalyzeDuration { stream: 0 });
        assert_eq!(analysis.packets, 8);
        let state = analysis.streams.first().expect("video state");
        assert_eq!(state.duration_count, 6);
        assert!(state.frame_delay_evidence);
    }

    #[test]
    fn run_empty_packets_end_at_the_packet_cap() {
        struct Endless(Vec<StreamSetup>);
        impl PacketSource for Endless {
            fn format_name(&self) -> &'static str {
                "test"
            }
            fn no_timestamps(&self) -> bool {
                false
            }
            fn no_header(&self) -> bool {
                true
            }
            fn streams(&self) -> &[StreamSetup] {
                &self.0
            }
            fn next_packet(&mut self) -> Result<Option<Packet>> {
                Ok(Some(Packet {
                    stream: 0,
                    size: 0,
                    dts: None,
                    pts: None,
                    duration: 0,
                    params_known: false,
                }))
            }
        }
        assert!(matches!(
            run(&mut Endless(vec![raw_audio()])),
            Err(Error::Unsupported(_))
        ));
    }

    proptest::proptest! {
        #[test]
        fn run_random_packets_never_panic(
            raw in proptest::collection::vec(
                (0usize..3, 0u64..100_000, proptest::option::of(proptest::num::i64::ANY), proptest::num::i64::ANY, proptest::bool::ANY),
                0..300,
            ),
            no_header in proptest::bool::ANY,
        ) {
            let packets = raw
                .into_iter()
                .map(|(stream, size, dts, duration, params_known)| Packet { stream, size, dts, pts: dts, duration, params_known })
                .collect::<Vec<_>>();
            let mut video = raw_audio();
            video.kind = StreamKind::Video;
            video.fps_frames = 20;
            video.avg_frame_rate = Some((25, 1));
            let mut source = Script { setups: vec![raw_audio(), video], packets: packets.into_iter(), no_header };
            let _ = run(&mut source);
        }
    }
}
