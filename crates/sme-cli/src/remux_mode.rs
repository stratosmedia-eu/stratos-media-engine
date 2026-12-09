// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.
// Copyright (c) 2012 Nicolas George
// Derived from: ffmpeg/libavformat/concatdec.c @ 1041abdc962f

//! The direct-stream family run by the engine (CLI-04): a command that routed to
//! [`crate::route::Family::DirectStreamHls`] is mapped onto an [`HlsConfig`] and run by `sme_media`'s HLS run loop,
//! **only when the run reproduces FFmpeg's output exactly** (the same rule as the probe family's gate). Everything
//! the engine cannot do yet goes to the fallback, decided before any output file exists:
//!
//! - inputs: MP4/MOV/M4V/M4A, and Matroska/WebM with H.264 and AAC-LC (`sme_media::remux::mkv_remux`); `-ss` for
//!   both;
//! - streams: `-map 0:v:0 -map 0:a:<n>` (with an optional `-map -0:s`), both copied; `-tag:v hvc1` only when the input's
//!   sample entry already is `hvc1`; the input must have both streams. Or Jellyfin's audio-only line: `-vn -acodec
//!   copy` without maps, for an MP4 input with exactly one audio stream and no subtitle stream (with `-ss` no video
//!   other than cover art), with `-avoid_negative_ts disabled` and no segment options (the muxer's own fragments,
//!   timestamps kept);
//! - two shapes of the muxer's settings, each measured against the reference: Jellyfin's (`-avoid_negative_ts disabled`
//!   and `-hls_segment_options movflags=+frag_discont+skip_sidx`: timestamps kept, no `sidx`) and Stratos's (neither
//!   option: the muxer's own defaults, [`FragmentMode::Continuous`]: timestamps moved to start at zero, `-output_ts_offset`
//!   added, a `sidx` per track and segment); a mix of the two goes to the fallback; `-copyts` is required;
//! - files: `-y`, an explicit `-hls_segment_filename` with `%d`, an `-hls_fmp4_init_filename` without a folder, an
//!   `-hls_base_url` only as a relative folder (Jellyfin's `hls/<name>/`); `-hls_time` as plain seconds.
//!
//! Known difference to FFmpeg, also for exact matches: no progress lines on stderr (`frame= … time=`); Jellyfin reads the
//! segment files, not those lines, for direct stream (CLI-02 lists them).

use crate::args::{CommandLine, MapSource, Opt, OptValue};
pub use crate::input::ProgressTarget;
use crate::input::{Input, Location, has_protocol, locate, output_path, progress_target, whitelist};
use crate::job_control::{Keyboard, Progress, piped_stdin};
use crate::stream_spec::{StreamSpec, StreamType};
use sme_media::analysis::limits::Budget;
use sme_media::fmp4::init::{
    TrackInit, VideoEntryMeta, ac3_box_bit_rate, mp4a_object_type, with_bit_rate, with_es_id,
    with_hevc_array_completeness, with_video_boxes,
};
use sme_media::matroska::packet_payloads::MatroskaPayloads;
use sme_media::probe::{Container, StreamKind};
use sme_media::remux::ac3_transcode::{
    Ac3TranscodeSource, Gain, OutputCodec, SourceClock, SourceCodec, SourceTiming, trim_start_us, validate_mp3_source,
    validate_truehd_source,
};
use sme_media::remux::builder::FragmentMode;
use sme_media::remux::mkv_remux::{
    copy_encoder_name, open_remux_for_audio_transcode, open_remux_owned as open_matroska,
    open_remux_with_content_encodings,
};
use sme_media::remux::mp3_source::Mp3PacketSource;
use sme_media::remux::mp4_source::Mp4PacketSource;
use sme_media::remux::run::{FileSink, Resume, RunTrack, run_hls_controlled};
use sme_media::remux::session::{HlsConfig, Packet, PacketSource, PlaylistType};
use sme_media::remux::ts_run::{TsTrack, run_hls_ts_controlled};
use sme_media::remux::ts_source::{TsPacketSource, seek_bias_us};
use sme_media::source::{ByteSource, ReaderSource};
use sme_media::ts_mux::TsCodec;
use sme_media::video_signal::colour_numbers;
use std::io::Write;
use std::ops::ControlFlow;
use std::time::Duration;

/// The audio re-encoding of Jellyfin's HLS line, `-codec:a:0 ac3|eac3|aac -ac <channels> -ab <bit_rate>`.
pub use sme_media::remux::ac3_transcode::Ac3Params as Ac3Encode;

/// The segment pattern as the run names segments. A `file:` URL without a folder (Stratos's
/// `-hls_segment_filename file:segment-%d.m4s`) keeps its `file:`: the reference lists such a segment in the playlist as
/// `file:segment-0.m4s` and writes the file `segment-0.m4s` in the working folder (measured); the file sink drops
/// the `file:` when it creates the file. Every other form is [`output_path`]'s.
fn segment_pattern(url: &str) -> Option<String> {
    match url.strip_prefix("file:") {
        Some(name) if !name.is_empty() && !name.contains('/') && !name.contains('|') && !has_protocol(name) => {
            Some(url.to_owned())
        }
        _ => output_path(url),
    }
}

/// More segments than one run can make: a segment needs at least one video key frame, and 2^32 of them would take an
/// MP4 index past `MAX_INDEX_ENTRIES` or a Matroska file with more than 64 GiB of block headers alone (16 bytes or
/// more each). Bounds `-start_number`.
const MAX_SEGMENTS_PER_RUN: i64 = 1 << 32;

/// FFmpeg's default `-hls_fmp4_init_filename`.
const DEFAULT_INIT_NAME: &str = "init.mp4";

/// Inputs the engine remuxes today (the extension, lower case).
const ENGINE_INPUTS: &[&str] = &["mp4", "m4v", "m4a", "mov", "mkv", "webm", "ts", "m2ts", "flac", "mp3"];

/// A command the engine runs: what to read, the run's settings and where the playlist goes.
#[derive(Debug, Clone, PartialEq)]
pub struct RemuxPlan {
    /// Where the input is read from (a local path or a loopback HTTP resource).
    pub input: Location,
    /// The requested input analysis limits, checked when the TS mux path uses them.
    analysis_budget: Result<Budget, &'static str>,
    concat: Option<crate::concat_input::Options>,
    /// The playlist path (the command's output).
    pub playlist: String,
    /// The input `-ss` in microseconds (`None`: no seek).
    pub start_us: Option<i64>,
    /// `-map_metadata -1`: the tracks' language and other metadata are not copied (`mdhd` says `und`).
    pub drop_metadata: bool,
    /// Where `-progress` goes, if the command asked for it.
    pub progress: Option<ProgressTarget>,
    stats_period: Duration,
    stdin: bool,
    info: bool,
    /// Which audio stream `-map 0:a:<n>` names.
    pub audio_index: usize,
    /// `-map 0:<i> -map 0:<j>`: the absolute stream indexes (video, audio), when the command names streams that way; they
    /// are checked against the input when it is opened (`None`: the typed `-map 0:v:0 -map 0:a:<n>`).
    pub absolute_maps: Option<[usize; 2]>,
    /// `-tag:v hvc1` was given.
    pub tag_hvc1: bool,
    /// An explicit AAC ADTS-to-MP4 stream filter.
    pub aac_filter: bool,
    /// Jellyfin's audio-only line (`-vn -acodec copy`, no `-map`): FFmpeg's own stream selection picks the
    /// input's audio stream, which the run requires to be the only audio and no subtitle stream to be present.
    pub audio_only: bool,
    /// `-codec:a:0 ac3|aac -ac <n> -ab <b>`: the audio re-encoded to AC-3 or AAC instead of copied.
    pub audio_ac3: Option<Ac3Encode>,
    /// `-codec:v:0 libx264 ...`: the video re-encoded (VID-02b, GPL build) instead of copied.
    pub video_x264: Option<crate::video_encode::X264Request>,
    /// `-copyts`: timestamps kept. Only Stratos's libx264 line runs without it (VID-03): every timestamp then moves
    /// back by the input's start time and the `-ss` ([`InputOffset::StartAndSeek`]).
    pub copyts: bool,
    /// The run's settings (`tracks`: the probe stream indexes of the mapped video and audio, in map order).
    pub config: HlsConfig,
    /// `-hls_segment_type mpegts` (TS-05): MPEG-TS segments instead of fMP4.
    pub ts: Option<TsPlan>,
}

/// The settings of Jellyfin's TS line (TS-05) beyond [`HlsConfig`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TsPlan {
    /// `-max_delay` in microseconds (FFmpeg's default 0.7 s without it).
    pub max_delay_us: i64,
    /// `-bsf:v h264_mp4toannexb` (`Some(false)`) or `hevc_mp4toannexb` (`Some(true)`): the filter the command names.
    pub explicit_bsf: Option<bool>,
    /// `-start_at_zero`: with `-copyts`, the input's start time is taken off every timestamp.
    pub start_at_zero: bool,
}

/// `-max_delay` when the command gives none: the command line tool's `mux_max_delay` of 0.7 s.
const DEFAULT_MAX_DELAY_US: i64 = 700_000;

fn text(opt: &Opt) -> Option<&str> {
    match &opt.value {
        OptValue::Text(t) => Some(t),
        _ => None,
    }
}

/// `-hls_time` in microseconds from plain seconds (`6`, `6.5`, at most 6 decimals); `None` for other forms.
fn micros(seconds: &str) -> Option<u64> {
    let (whole, fraction) = seconds.split_once('.').unwrap_or((seconds, ""));
    if whole.is_empty() || fraction.len() > 6 || !(whole.bytes().chain(fraction.bytes()).all(|b| b.is_ascii_digit())) {
        return None;
    }
    let scale = 10u64.pow(6 - u32::try_from(fraction.len()).ok()?);
    let fraction = if fraction.is_empty() {
        0
    } else {
        fraction.parse::<u64>().ok()?
    };
    whole
        .parse::<u64>()
        .ok()?
        .checked_mul(1_000_000)?
        .checked_add(fraction.checked_mul(scale)?)
}

/// Longest `-ss` text read (the route's limit as well); a longer one is not a time Jellyfin writes.
const MAX_SS_BYTES: usize = 16;

/// `-ss` as FFmpeg's `av_parse_time` reads a duration, for the forms Jellyfin and Stratos write: seconds (`7`, `7.5`) or
/// `[[HH:]MM:]SS[.fraction]`, in microseconds. Digits after the sixth decimal are ignored, as FFmpeg does. Signs, unit
/// suffixes (`ms`), exponents and more than three clock fields are `None` (the command goes to FFmpeg).
pub fn ss_micros(text: &str) -> Option<i64> {
    if text.is_empty() || text.len() > MAX_SS_BYTES {
        return None;
    }
    let (clock, fraction) = text.split_once('.').unwrap_or((text, ""));
    if !fraction.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let mut seconds: i64 = 0;
    let mut fields = 0;
    for field in clock.split(':') {
        fields += 1;
        if fields > 3 || field.is_empty() || !field.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        seconds = seconds.checked_mul(60)?.checked_add(field.parse::<i64>().ok()?)?;
    }
    let mut micros: i64 = 0;
    let mut place = 100_000;
    for digit in fraction.bytes().take(6) {
        micros += place * i64::from(digit - b'0');
        place /= 10;
    }
    seconds.checked_mul(1_000_000)?.checked_add(micros)
}

/// `-output_ts_offset` as FFmpeg's `av_parse_time` reads a duration, with an optional leading `-` (the forms of
/// [`ss_micros`]); in microseconds.
pub fn signed_micros(text: &str) -> Option<i64> {
    match text.strip_prefix('-') {
        Some(rest) => ss_micros(rest).and_then(i64::checked_neg),
        None => ss_micros(text),
    }
}

fn extension(path: &str) -> Option<String> {
    let name = path.rsplit(['/', '\\']).next()?;
    Some(name.rsplit_once('.')?.1.to_ascii_lowercase())
}

/// Maps a routed direct-stream command onto a plan, or says why the engine does not run it (then it goes to the
/// fallback). Reads nothing.
pub fn plan(command: &CommandLine) -> Result<RemuxPlan, &'static str> {
    let ([input], [output]) = (command.inputs.as_slice(), command.outputs.as_slice()) else {
        return Err("not one input and one output");
    };
    let concat = crate::concat_input::options(&input.options)?;
    let protocols = whitelist(&input.options);
    let location = if concat.is_some() {
        crate::concat_input::script_location(&input.url, protocols)
    } else {
        locate(&input.url, protocols)
    }
    .ok_or("an input the engine does not read")?;
    // A file is chosen by its extension; an HTTP resource has none, so its container is read from the bytes when the
    // run opens it (anything but MP4/MOV is then `NotRun`).
    if concat.is_none()
        && let Location::File(path) = &location
        && !extension(path).is_some_and(|e| ENGINE_INPUTS.contains(&e.as_str()))
    {
        return Err("input container not remuxed by the engine yet");
    }
    // The TS AAC copy path uses the probing options to reproduce the bit rate written in MP4.
    if input.options.iter().any(|o| {
        !matches!(
            o.name.as_str(),
            "analyzeduration" | "probesize" | "fflags" | "protocol_whitelist" | "ss" | "f" | "safe"
        )
    }) {
        return Err("an input option the engine does not run");
    }
    let mut seeks = input.options.iter().filter(|o| o.name == "ss");
    let start_us = match (seeks.next(), seeks.next()) {
        (None, _) => None,
        (Some(opt), None) => Some(
            text(opt)
                .and_then(ss_micros)
                .ok_or("an -ss form the engine does not read")?,
        ),
        _ => return Err("more than one -ss"),
    };
    if crate::route::overwrite_mode(command).is_none() {
        return Err("without exactly one of -y and -n");
    }
    let progress = command
        .global
        .iter()
        .find(|o| o.name == "progress")
        .map(|o| {
            text(o)
                .and_then(progress_target)
                .ok_or("a -progress target the engine does not write")
        })
        .transpose()?;
    let stats_period = command
        .global
        .iter()
        .filter(|opt| opt.name == "stats_period")
        .try_fold(STATS_PERIOD, |_, opt| {
            text(opt).and_then(stats_period).ok_or("an invalid -stats_period")
        })?;
    let stdin = command
        .global
        .iter()
        .rfind(|opt| matches!(opt.name.as_str(), "stdin" | "nostdin"))
        .is_none_or(|opt| opt.name == "stdin");
    let info = command
        .global
        .iter()
        .rfind(|opt| matches!(opt.name.as_str(), "v" | "loglevel"))
        .is_none_or(|opt| text(opt) == Some("info"));
    let mut maps = Vec::new();
    let mut audio_index = 0usize;
    let mut absolute: Vec<usize> = Vec::new();
    let mut tag_hvc1 = false;
    let mut aac_filter = false;
    let (mut no_video, mut copy_any_audio) = (false, false);
    let mut segment_options = false;
    let (mut copyts, mut keep_negative, mut copy_video, mut copy_audio) = (false, false, false, false);
    let mut config = HlsConfig {
        hls_time_us: 2_000_000, // FFmpeg's default
        start_number: 0,
        playlist_type: PlaylistType::Vod,
        init_name: DEFAULT_INIT_NAME.to_owned(),
        segment_pattern: String::new(),
        tracks: Vec::new(),
        output_ts_offset_us: 0,
        make_non_negative: true,
        base_url: String::new(),
        fragment_mode: FragmentMode::Continuous,
    };
    let mut drop_metadata = false;
    let (mut ts, mut bsf, mut start_at_zero, mut init_given) = (false, None, false, false);
    let mut global_header = false;
    let mut max_delay_us = DEFAULT_MAX_DELAY_US;
    let (mut encode, mut channels, mut bit_rate) = (None, None, None);
    let mut profile_low = false;
    let mut sample_rate = None;
    let mut volume = None;
    let mut x264 = crate::video_encode::X264Request::default();
    let (mut encode_x264, mut x264_options, mut threads) = (false, false, 0i32);
    for opt in &output.options {
        let value = match &opt.value {
            OptValue::Text(t) | OptValue::Filter(t) => t.as_str(),
            _ => "",
        };
        if x264.take(opt, value)? {
            x264_options = true;
            continue;
        }
        match (opt.name.as_str(), &opt.value) {
            ("map", OptValue::Map(map)) => match &map.source {
                MapSource::Stream {
                    spec: Some(StreamSpec::TypeIndex(kind @ StreamType::Video, 0)),
                    ..
                } if !map.negative => maps.push(*kind),
                MapSource::Stream {
                    spec: Some(StreamSpec::TypeIndex(kind @ StreamType::Audio, n)),
                    ..
                } if !map.negative => {
                    audio_index = usize::try_from(*n).map_err(|_| "an audio index that is too large")?;
                    maps.push(*kind);
                }
                // An absolute index (`-map 0:0 -map 0:1`, older Stratos builds): checked when the input is opened.
                MapSource::Stream {
                    spec: Some(StreamSpec::Index(i)),
                    ..
                } if !map.negative => {
                    absolute.push(usize::try_from(*i).map_err(|_| "a stream index that is too large")?)
                }
                // `-map -0:s` drops subtitles: nothing to do.
                MapSource::Stream { .. } if map.negative => {}
                _ => return Err("a map the engine does not run"),
            },
            ("c" | "codec", _) => match opt.spec {
                Some(StreamSpec::TypeIndex(StreamType::Video, 0) | StreamSpec::Type(StreamType::Video)) => {
                    match text(opt) {
                        // Jellyfin's software line (VID-02b); the route admits it only in the GPL build.
                        Some("libx264") if crate::video_encode::LIBX264 => encode_x264 = true,
                        _ => copy_video = true,
                    }
                }
                Some(StreamSpec::TypeIndex(StreamType::Audio, 0) | StreamSpec::Type(StreamType::Audio)) => {
                    match text(opt) {
                        Some("ac3") if encode.is_none() => encode = Some(OutputCodec::Ac3),
                        Some("eac3") if encode.is_none() => encode = Some(OutputCodec::Eac3),
                        Some("aac") if encode.is_none() => encode = Some(OutputCodec::Aac),
                        Some("ac3" | "eac3" | "aac") => return Err("two audio encoders"),
                        _ => copy_audio = true,
                    }
                }
                _ => return Err("a codec option the engine does not run"),
            },
            // AAC-LC, the AAC encoder's default.
            ("profile", _)
                if text(opt) == Some("aac_low")
                    && matches!(
                        opt.spec,
                        Some(StreamSpec::Type(StreamType::Audio) | StreamSpec::TypeIndex(StreamType::Audio, 0))
                    ) =>
            {
                profile_low = true;
            }
            ("ac", _) if opt.spec.is_none() => {
                channels = text(opt).and_then(|t| t.parse::<u32>().ok());
            }
            ("ab", _) if opt.spec.is_none() => {
                bit_rate = text(opt).and_then(|t| t.parse::<u32>().ok());
            }
            ("ar", _) if sample_rate.is_none() => {
                sample_rate = Some(crate::route::hls_audio_rate(opt).ok_or("an -ar value the engine does not run")?);
            }
            // Jellyfin's downmix boost: `volume=<n>` ahead of the encoder; 1 changes nothing.
            ("af", OptValue::Filter(filter)) if opt.spec.is_none() => {
                let gain = crate::route::volume_gain(filter).ok_or("an audio filter the engine does not run")?;
                volume = if gain == 1.0 { None } else { Gain::new(gain) };
            }
            ("tag", _)
                if text(opt) == Some("hvc1")
                    && matches!(
                        opt.spec,
                        Some(StreamSpec::Type(StreamType::Video) | StreamSpec::TypeIndex(StreamType::Video, 0))
                    ) =>
            {
                tag_hvc1 = true;
            }
            ("vn", _) if opt.spec.is_none() => no_video = true,
            ("acodec", _) if opt.spec.is_none() => match text(opt) {
                Some("copy") => copy_any_audio = true,
                Some("aac") if encode.is_none() => encode = Some(OutputCodec::Aac),
                Some("ac3") if encode.is_none() => encode = Some(OutputCodec::Ac3),
                Some("eac3") if encode.is_none() => encode = Some(OutputCodec::Eac3),
                _ => return Err("an audio codec the engine does not encode"),
            },
            // Jellyfin's `-strict -2` for Opus (and DTS, TrueHD) in MP4: lets the muxer take an experimental codec; it
            // changes no byte of a copy the muxer takes anyway (measured on Opus).
            ("strict", _) if text(opt) == Some("-2") && opt.spec.is_none() => {}
            ("hls_base_url", _) => {
                let base = text(opt).unwrap_or_default();
                // The playlist writer refuses an entry that is absolute, has a scheme or leaves the folder; such a base
                // is the reference's to run, decided before any file exists.
                if base.is_empty() || sme_media::hls_playlist::check_uri(&format!("{base}0.mp4")).is_err() {
                    return Err("an -hls_base_url the engine does not write");
                }
                config.base_url = base.to_owned();
            }
            ("output_ts_offset", _) => {
                config.output_ts_offset_us = text(opt)
                    .and_then(signed_micros)
                    .ok_or("an -output_ts_offset form the engine does not read")?;
            }
            ("copyts", _) => copyts = true,
            ("avoid_negative_ts", _) => keep_negative = text(opt) == Some("disabled"),
            ("hls_time", _) => config.hls_time_us = text(opt).and_then(micros).ok_or("-hls_time form")?,
            ("start_number", _) => {
                // The HLS muxer's range is 0 to INT64_MAX (libavformat/hlsenc.c:3128); FFmpeg refuses more.
                // Its segment counter is a signed 64-bit number that overflows past INT64_MAX, where sme would go on
                // counting: a start within MAX_SEGMENTS_PER_RUN of it is left to the fallback.
                config.start_number = text(opt)
                    .and_then(|t| t.parse::<i64>().ok())
                    .filter(|&n| n <= i64::MAX - MAX_SEGMENTS_PER_RUN)
                    .and_then(|n| u64::try_from(n).ok())
                    .ok_or("-start_number form")?;
            }
            ("hls_segment_filename", _) => {
                config.segment_pattern = segment_pattern(text(opt).unwrap_or_default())
                    .ok_or("an -hls_segment_filename the engine does not write")?;
            }
            ("hls_fmp4_init_filename", _) => {
                init_given = true;
                config.init_name = text(opt).unwrap_or_default().to_owned();
            }
            ("hls_segment_type", _) if text(opt) == Some("mpegts") => ts = true,
            ("bsf", _) if crate::route::aac_adts_filter(opt) && !aac_filter => aac_filter = true,
            ("bsf", _)
                if matches!(
                    opt.spec,
                    Some(StreamSpec::Type(StreamType::Video) | StreamSpec::TypeIndex(StreamType::Video, 0))
                ) =>
            {
                bsf = match text(opt) {
                    Some("h264_mp4toannexb") if bsf.is_none() => Some(false),
                    Some("hevc_mp4toannexb") if bsf.is_none() => Some(true),
                    _ => return Err("a -bsf:v the engine does not run"),
                };
            }
            ("start_at_zero", _) => start_at_zero = true,
            // Jellyfin's TS event line: an encoder flag, no byte of a copy changes (measured, TS-05).
            ("flags", _) if opt.spec.is_none() && text(opt) == Some("-global_header") => global_header = true,
            ("max_delay", _) => {
                max_delay_us = text(opt)
                    .and_then(|t| t.parse::<i64>().ok())
                    .filter(|d| (0..=i64::from(i32::MAX)).contains(d))
                    .ok_or("a -max_delay the engine does not read")?;
            }
            // Settings without an effect on a copy into fMP4 HLS of one input (the route checked their values).
            // These change the output: only the values the engine produces are served, anything else falls back
            // (E-03: never guess).
            ("f", _) if text(opt) == Some("hls") => {}
            ("hls_segment_type", _) if text(opt) == Some("fmp4") => {}
            ("hls_list_size", _) if text(opt) == Some("0") => {}
            ("hls_playlist_type", _) => {
                config.playlist_type = match text(opt) {
                    Some("vod") => PlaylistType::Vod,
                    Some("event") => PlaylistType::Event,
                    _ => return Err("an -hls_playlist_type the engine does not run"),
                };
            }
            ("f" | "hls_segment_type" | "hls_list_size", _) => {
                return Err("an output format value the engine does not run");
            }
            // Jellyfin's value, which the reference goldens were made with; other movflags change the segments.
            ("hls_segment_options", _) if text(opt) == Some("movflags=+frag_discont+skip_sidx") => {
                segment_options = true
            }
            ("hls_segment_options", _) => return Err("an -hls_segment_options value the engine does not run"),
            // No subtitle and no data streams: a no-op when the maps are explicit (they are required below).
            ("sn" | "dn", _) => {}
            ("map_metadata", _) => drop_metadata = true, // the route admits only `-1`
            // `-threads` is the encoder's thread count (0: auto); a copy has no use for it.
            ("threads", _) => {
                threads = text(opt)
                    .and_then(|t| t.parse::<i32>().ok())
                    .filter(|t| (0..=256).contains(t))
                    .ok_or("a -threads value the engine does not run")?;
            }
            ("map_chapters" | "max_muxing_queue_size", _) => {}
            _ => return Err("an output option the engine does not run"),
        }
    }
    if profile_low && encode != Some(OutputCodec::Aac) {
        return Err("-profile:a aac_low without the AAC encoder");
    }
    // The transcode requires `-ac` and `-ab`. The chosen encoder decides which explicit rates it takes.
    let audio_ac3 = if let Some(codec) = encode {
        if sample_rate.is_some_and(|rate| !codec.rates().contains(&rate)) {
            return Err("an -ar value the encoder does not take");
        }
        if copy_audio || copy_any_audio {
            return Err("an audio transcode mixed with a copy of the audio");
        }
        match (channels, bit_rate) {
            (Some(channels @ (1 | 2 | 6)), Some(bit_rate @ 32_000..=640_000)) => {
                copy_audio = true;
                Some(Ac3Encode {
                    // The probe names the source codec; `transcode_audio` sets it.
                    source: SourceCodec::Ac3,
                    codec,
                    channels,
                    bit_rate,
                    sample_rate,
                    volume,
                })
            }
            _ => return Err("an audio transcode without -ac 1|2|6 and -ab 32000..640000"),
        }
    } else if channels.is_some() || bit_rate.is_some() || sample_rate.is_some() || volume.is_some() {
        return Err("-ac, -ab or -ar without an audio transcode");
    } else {
        None
    };
    // The video transcode takes libx264's options and `-vf`; they mean nothing to a copy.
    let video_x264 = if encode_x264 {
        if copy_video {
            return Err("a libx264 transcode mixed with a copy of the video");
        }
        copy_video = true;
        x264.threads = threads;
        Some(x264)
    } else if x264_options {
        return Err("libx264 options without a libx264 transcode");
    } else {
        None
    };
    // Jellyfin's audio-only line uses `-vn -acodec` and omits the stream maps.
    let audio_only = no_video || copy_any_audio;
    let absolute_maps = if audio_only {
        if !(no_video && (copy_any_audio || audio_ac3.is_some()))
            || !maps.is_empty()
            || !absolute.is_empty()
            || copy_video
            || (copy_audio && audio_ac3.is_none())
            || tag_hvc1
            || config.output_ts_offset_us != 0
        {
            return Err("an audio-only line other than -vn -acodec without maps");
        }
        None
    } else {
        // Either `-map 0:v:0 -map 0:a:<n>` or two absolute indexes, never a mix.
        let absolute_maps = match (maps.as_slice(), absolute.as_slice()) {
            ([StreamType::Video, StreamType::Audio], []) => None,
            ([], &[video, audio]) => Some([video, audio]),
            _ => return Err("not exactly -map 0:v:0 -map 0:a:<n> (or two absolute indexes) copied"),
        };
        if !copy_video || !copy_audio {
            return Err("not exactly -map 0:v:0 -map 0:a:<n> (or two absolute indexes) copied");
        }
        absolute_maps
    };
    if !copyts && video_x264.is_none() {
        return Err("without -copyts");
    }
    // Jellyfin's TS line (TS-05): `-copyts -avoid_negative_ts disabled`, video and audio copied, metadata dropped, no fMP4
    // option; `-bsf:v` and `-start_at_zero` as Jellyfin adds them. Everything else in TS is the reference's.
    let ts = if ts {
        if !keep_negative
            || segment_options
            || init_given
            || audio_only
            || aac_filter
            || audio_ac3.is_some()
            || video_x264.is_some()
        {
            return Err("TS segments with settings other than Jellyfin's copy line");
        }
        if !drop_metadata || config.output_ts_offset_us != 0 {
            return Err("TS segments without -map_metadata -1 or with -output_ts_offset");
        }
        config.make_non_negative = false;
        config.fragment_mode = FragmentMode::Discontinuous;
        Some(TsPlan {
            max_delay_us,
            explicit_bsf: bsf,
            start_at_zero,
        })
    } else if bsf.is_some() || start_at_zero || global_header {
        return Err("-bsf:v, -start_at_zero or -flags without TS segments");
    } else {
        None
    };
    // Jellyfin's two settings together, or neither (Stratos): each shape is what the goldens were made with. Jellyfin's
    // audio-only line has `-avoid_negative_ts disabled` without the segment options (no video, so no `frag_discont`):
    // the muxer's own fragments with the timestamps kept.
    match (keep_negative, segment_options, audio_only) {
        _ if ts.is_some() => {}
        (true, true, false) => {
            config.make_non_negative = false;
            config.fragment_mode = FragmentMode::Discontinuous;
        }
        (true, false, true) => config.make_non_negative = false,
        (false, false, false) => {}
        _ => return Err("-avoid_negative_ts and -hls_segment_options in a mix the engine does not run"),
    }
    // FFmpeg's template rule (`ff_bprint_get_frame_filename`, libavformat/utils.c:293): `%%` is a `%`, `%Nd` pads, a
    // second `%d` or any other `%` fails the run. The engine writes the one form where its naming is FFmpeg's: a single
    // `%`, followed by `d`.
    if !(config.segment_pattern.matches('%').count() == 1 && config.segment_pattern.contains("%d")) {
        return Err("without an -hls_segment_filename with exactly one %d and no other %");
    }
    // The video transcode is proven in two shapes (VID-02b, VID-03): Jellyfin's (`-copyts` with its muxer settings) and
    // Stratos's (no `-copyts`, the muxer's defaults, `-output_ts_offset`), each with or without an input `-ss`.
    let jellyfin_shape =
        copyts && config.fragment_mode == FragmentMode::Discontinuous && config.output_ts_offset_us == 0;
    let stratos_shape = !copyts && config.fragment_mode == FragmentMode::Continuous;
    if video_x264.is_some() && !jellyfin_shape && !stratos_shape {
        return Err("a libx264 transcode with muxer settings other than Jellyfin's or Stratos's");
    }
    if config.init_name.is_empty() || config.init_name.contains(['/', '\\']) {
        return Err("an init file name with a folder");
    }
    let analysis_budget = crate::probe_mode::budget(&input.options);
    if concat.is_some() && !analysis_budget.is_ok_and(crate::concat_input::supported_budget) {
        return Err("concat remux requires the default analysis budgets or larger");
    }
    if concat.is_some() && progress.is_some() {
        return Err("concat remux uses the copy line without a separate progress output");
    }
    if concat.is_some()
        && (ts.is_none()
            || start_us.is_some()
            || !copyts
            || audio_only
            || aac_filter
            || tag_hvc1
            || audio_ac3.is_some()
            || video_x264.is_some())
    {
        return Err("concat remux requires separately validated TS copy inputs without a seek");
    }
    Ok(RemuxPlan {
        input: location,
        concat,
        analysis_budget,
        audio_index,
        absolute_maps,
        tag_hvc1,
        aac_filter,
        audio_only,
        audio_ac3,
        video_x264,
        copyts,
        drop_metadata,
        start_us,
        progress,
        stats_period,
        stdin,
        info,
        playlist: output_path(&output.url).ok_or("an output the engine does not write")?,
        config,
        ts,
    })
}

/// Why a planned run did not run (`NotRun`: nothing was written, the fallback can take the command) or failed
/// (`Failed`: output may be partly written; `sme` exits 1 as FFmpeg does for a failed run).
#[derive(Debug)]
pub enum RemuxOutcome {
    /// Done: every segment, the init segment and the playlist are written.
    Done,
    /// Not run, nothing written; the reason is for the log.
    NotRun(String),
    /// Failed while writing.
    Failed(String),
}

/// Period for periodic `progress=continue` updates (0.5 s, matching FFmpeg's `-stats_period`).
pub const STATS_PERIOD: Duration = Duration::from_millis(500);

pub(crate) fn stats_period(text: &str) -> Option<Duration> {
    let micros = u64::try_from(ss_micros(text)?).ok()?;
    (micros > 0).then(|| Duration::from_micros(micros))
}

/// A clock that measures elapsed time for periodic progress updates.
pub trait Clock {
    /// Time elapsed since the clock's baseline.
    fn elapsed(&self) -> std::time::Duration;
}

/// A clock based on system time (`std::time::Instant`).
#[derive(Debug)]
pub struct SystemClock {
    start: std::time::Instant,
}

impl Default for SystemClock {
    fn default() -> Self {
        Self {
            start: std::time::Instant::now(),
        }
    }
}

impl Clock for SystemClock {
    fn elapsed(&self) -> std::time::Duration {
        self.start.elapsed()
    }
}

/// The progress report format for periodic updates (`continue`) and completion (`end`).
pub fn progress_text_with_status(video_packets: u64, status: &str) -> String {
    format!(
        "frame={video_packets}\nfps=0.00\nstream_0_0_q=-1.0\nbitrate=N/A\ntotal_size=N/A\nout_time_us=0\nout_time_ms=0\n\
         out_time=00:00:00.000000\ndup_frames=0\ndrop_frames=0\nspeed=   0x\nprogress={status}\n"
    )
}

/// The progress report of a finished run (`progress=end`), as FFmpeg's `print_report` writes the last block.
pub fn progress_text(video_packets: u64) -> String {
    progress_text_with_status(video_packets, "end")
}

/// The progress report of an in-progress periodic update (`progress=continue`).
pub fn progress_continue_text(video_packets: u64) -> String {
    progress_text_with_status(video_packets, "continue")
}

fn write_progress_block(target: &ProgressTarget, text: &str) -> std::io::Result<()> {
    match target {
        ProgressTarget::Stdout => {
            let mut out = std::io::stdout().lock();
            out.write_all(text.as_bytes())?;
            out.flush()
        }
        ProgressTarget::Stderr => std::io::stderr().lock().write_all(text.as_bytes()),
        ProgressTarget::File(path) => {
            use std::io::Write;
            let mut file = std::fs::OpenOptions::new().create(true).append(true).open(path)?;
            file.write_all(text.as_bytes())
        }
    }
}

fn write_progress(target: &ProgressTarget, video_packets: u64) -> std::io::Result<()> {
    write_progress_block(target, &progress_text(video_packets))
}

/// Runs a plan using the default system clock: probes the input, maps streams, and runs.
pub fn run(plan: &RemuxPlan) -> RemuxOutcome {
    run_with_clock(plan, &SystemClock::default())
}

/// Which streams a remux copies and how: the parts of a plan [`prepare`] needs (the HLS and the progressive plans
/// share them).
#[derive(Debug, Clone, Copy)]
pub struct Selection<'a> {
    /// The destination uses MPEG-TS segments instead of MP4.
    pub ts_output: bool,
    /// Where the input is read from.
    pub input: &'a Location,
    /// The input `-ss` in microseconds.
    pub start_us: Option<i64>,
    /// Which audio stream `-map 0:a:<n>` names.
    pub audio_index: usize,
    /// The absolute `-map` indexes (video, audio), if the command names streams that way.
    pub absolute_maps: Option<[usize; 2]>,
    /// `-tag:v hvc1` was given.
    pub tag_hvc1: bool,
    /// An explicit AAC ADTS-to-MP4 stream filter.
    pub aac_filter: bool,
    /// `-map_metadata -1` was given.
    pub drop_metadata: bool,
    /// Jellyfin's audio-only line: the input's only audio stream, no video (see [`RemuxPlan::audio_only`]).
    pub audio_only: bool,
    /// The shift the command line tool adds to every packet before the muxer.
    pub offset: InputOffset,
    /// The audio is decoded and re-encoded, so a codec the engine only decodes (DTS) may be the source.
    pub audio_decoded: bool,
    /// VP9 video may be copied: measured for the HLS remux, not for the progressive MP4.
    pub vp9: bool,
    /// AV1 video may be copied: measured for the HLS remux, not for the progressive MP4.
    pub av1: bool,
    /// The video is decoded and re-encoded (the libx264 line): its packets keep the input's ticks, since the encoder's
    /// stream gets a time scale of its own (VID-04).
    pub video_encoded: bool,
}

/// The command line tool's input offset (`ts_offset`, `ffmpeg_demux.c`), which every timestamp gets before the muxer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputOffset {
    /// `-copyts` without `-start_at_zero`: none (the HLS remux).
    None,
    /// `-copyts -start_at_zero`: minus the input's start time.
    Start,
    /// No `-copyts`: minus the input's start time and the `-ss`.
    StartAndSeek,
}

/// A packet source with a fixed shift per stream, in the stream's time base.
struct Shifted {
    inner: Box<dyn PacketSource>,
    shifts: Vec<(usize, i64)>,
}

impl PacketSource for Shifted {
    fn next_packet(&mut self) -> sme_media::malformed::Result<Option<Packet>> {
        Ok(self.inner.next_packet()?.map(|mut p| {
            let shift = self.shifts.iter().find(|(s, _)| *s == p.stream).map_or(0, |(_, v)| *v);
            p.dts = p.dts.saturating_add(shift);
            p.pts = p.pts.map(|pts| pts.saturating_add(shift));
            p
        }))
    }
}

/// Packets whose times and durations are multiplied per stream (`movenc.c` rescaling a doubled video time base).
struct Scaled {
    inner: Box<dyn PacketSource>,
    factors: Vec<(usize, u32)>,
}

impl PacketSource for Scaled {
    fn next_packet(&mut self) -> sme_media::malformed::Result<Option<Packet>> {
        let Some(mut p) = self.inner.next_packet()? else {
            return Ok(None);
        };
        if let Some(&(_, factor)) = self.factors.iter().find(|(s, _)| *s == p.stream) {
            let overflow = || sme_media::malformed::Malformed::new(0, "a time beyond the rescaled time base");
            p.dts = p.dts.checked_mul(i64::from(factor)).ok_or_else(overflow)?;
            p.pts = p
                .pts
                .map(|pts| pts.checked_mul(i64::from(factor)).ok_or_else(overflow))
                .transpose()?;
            p.duration = p.duration.checked_mul(factor).ok_or_else(overflow)?;
        }
        Ok(Some(p))
    }
}

/// The packets of a run with the track setups they are muxed with.
type SourceAndSetups = (Box<dyn PacketSource>, Vec<(usize, TrackInit)>);

/// The video tracks whose time scale the MP4 muxer doubles (below 10000, `mov_init`): the track setup at the new time
/// scale (duration and edit media times with it) and the packets rescaled.
fn scale_video_timescales(
    packets: Box<dyn PacketSource>,
    mut setups: Vec<(usize, TrackInit)>,
    videos: &[usize],
) -> Result<SourceAndSetups, RemuxOutcome> {
    let refuse = || RemuxOutcome::NotRun("a video time scale the engine cannot rescale".to_owned());
    let mut factors = Vec::new();
    for (stream, init) in &mut setups {
        if !videos.contains(stream) || init.timescale >= 10_000 {
            continue;
        }
        let scaled = sme_media::remux::video_transcode::mux_timescale(init.timescale).ok_or_else(refuse)?;
        let factor = scaled / init.timescale;
        init.timescale = scaled;
        init.duration = init.duration.checked_mul(u64::from(factor)).ok_or_else(refuse)?;
        for edit in &mut init.edits {
            if edit.media_time >= 0 {
                edit.media_time = edit.media_time.checked_mul(i64::from(factor)).ok_or_else(refuse)?;
            }
        }
        factors.push((*stream, factor));
    }
    if factors.is_empty() {
        return Ok((packets, setups));
    }
    Ok((
        Box::new(Scaled {
            inner: packets,
            factors,
        }),
        setups,
    ))
}

/// `micros` in ticks of `1/scale`, rounded to nearest with halves away from zero (`av_rescale_q`).
pub(crate) fn ticks_nearest(micros: i64, scale: u32) -> Option<i64> {
    let num = i128::from(micros).checked_mul(i128::from(scale))?;
    let half = 500_000;
    let ticks = if num >= 0 {
        (num + half) / 1_000_000
    } else {
        -((-num + half) / 1_000_000)
    };
    i64::try_from(ticks).ok()
}

impl RemuxPlan {
    /// The stream selection of the plan.
    pub fn selection(&self) -> Selection<'_> {
        Selection {
            ts_output: self.ts.is_some(),
            input: &self.input,
            start_us: self.start_us,
            audio_index: self.audio_index,
            absolute_maps: self.absolute_maps,
            tag_hvc1: self.tag_hvc1,
            aac_filter: self.aac_filter,
            drop_metadata: self.drop_metadata,
            audio_only: self.audio_only,
            offset: if self.ts.is_some_and(|ts| ts.start_at_zero) {
                InputOffset::Start
            } else if self.copyts {
                InputOffset::None
            } else {
                InputOffset::StartAndSeek
            },
            audio_decoded: self.audio_ac3.is_some(),
            video_encoded: self.video_x264.is_some(),
            vp9: true,
            av1: true,
        }
    }
}

/// An opened remux, before anything is written: the probe, the packets of the mapped streams (sought to `-ss`) and
/// the output tracks in map order (video and audio, or the audio alone).
pub struct Prepared {
    /// The input's probe result.
    pub probe: sme_media::probe::ProbeResult,
    /// The packets of the input.
    pub packets: Box<dyn PacketSource>,
    /// The converted sample payloads when the source cannot point into the file.
    pub sample_bytes: Option<Box<dyn ByteSource>>,
    /// The output tracks, numbered from 1.
    pub tracks: Vec<RunTrack>,
    /// The probe stream indexes of the mapped streams in map order: video and audio, or the audio alone.
    pub streams: Vec<usize>,
    payloads: MatroskaPayloads,
}

/// Probes the input, maps `0:v:0` and `0:a:<n>` (or the absolute indexes) to its streams, checks the codecs the engine
/// copies, opens the packet source and builds the output tracks' sample entries as the reference muxer writes them.
/// Reads only; [`RemuxOutcome::NotRun`] when the engine does not reproduce the command.
pub fn prepare(plan: Selection<'_>) -> Result<Prepared, RemuxOutcome> {
    prepare_with_frame_prefixes(plan, false, Ok(Budget::default()))
}

/// Routes bare MP3 by its frame index when Xing/Info is absent. JSON probe keeps its stricter contract.
pub(crate) fn probe_transcode_input(
    source: &mut dyn ByteSource,
) -> sme_media::malformed::Result<sme_media::probe::ProbeResult> {
    match sme_media::probe::probe(source) {
        Err(_) if matches!(sme_media::probe::detect(source), Ok(Container::Mp3)) => Mp3PacketSource::probe_bare(source),
        result => result,
    }
}

fn prepare_with_frame_prefixes(
    plan: Selection<'_>,
    restore_headers: bool,
    analysis_budget: Result<Budget, &'static str>,
) -> Result<Prepared, RemuxOutcome> {
    let not_run = |what: &str, e: &dyn std::fmt::Display| RemuxOutcome::NotRun(format!("{what}: {e}"));
    let mut source = match Input::open(plan.input).and_then(ReaderSource::new) {
        Ok(source) => source,
        Err(e) => return Err(not_run("cannot open the input", &e.kind())),
    };
    let probed = if plan.audio_only && plan.audio_decoded {
        probe_transcode_input(&mut source)
    } else {
        sme_media::probe::probe(&mut source)
    };
    let mut probe = match probed {
        Ok(probe) => probe,
        Err(e) => return Err(not_run("probe", &e)),
    };
    let nth = |kind: StreamKind, n: usize| {
        probe
            .streams
            .iter()
            .enumerate()
            .filter(|(_, s)| s.kind == kind)
            .nth(n)
            .map(|(index, _)| index)
    };
    let count = |kind: StreamKind| probe.streams.iter().filter(|s| s.kind == kind).count();
    let (video, audio) = if plan.audio_only {
        // Without maps FFmpeg picks the "best" audio stream and adds a subtitle stream when the input has one; only
        // the input with a single audio stream and no subtitles is unambiguous. A video stream is dropped by `-vn`.
        let Some(audio) = nth(StreamKind::Audio, 0) else {
            return Err(RemuxOutcome::NotRun("the input lacks an audio stream".to_owned()));
        };
        if count(StreamKind::Audio) != 1 || count(StreamKind::Subtitle) != 0 {
            return Err(RemuxOutcome::NotRun(
                "an audio-only input with more than one audio or a subtitle stream".to_owned(),
            ));
        }
        // FFmpeg seeks its default stream (`av_find_default_stream_index`): a video stream unless every one is an
        // attached picture (cover art scores −400), then the audio.
        if plan.start_us.is_some()
            && probe
                .streams
                .iter()
                .any(|s| s.kind == StreamKind::Video && !s.disposition.attached_pic)
        {
            return Err(RemuxOutcome::NotRun(
                "an audio-only seek in an input with video".to_owned(),
            ));
        }
        (None, audio)
    } else {
        let (Some(video), Some(audio)) = (nth(StreamKind::Video, 0), nth(StreamKind::Audio, plan.audio_index)) else {
            return Err(RemuxOutcome::NotRun(
                "the input lacks a video or an audio stream".to_owned(),
            ));
        };
        // Absolute indexes name the first video stream and an audio stream, in that order (what `0:v:0` and `0:a:<n>`
        // would pick); anything else (a second video, audio first, a subtitle) is the reference's to run.
        match plan.absolute_maps {
            None => (Some(video), audio),
            Some([v, a]) => {
                if v != video || probe.streams.get(a).is_none_or(|s| s.kind != StreamKind::Audio) {
                    return Err(RemuxOutcome::NotRun(
                        "-map indexes that are not the first video stream and an audio stream".to_owned(),
                    ));
                }
                (Some(v), a)
            }
        }
    };
    // The output streams in map order: video, then audio (audio alone for the audio-only line).
    let streams: Vec<usize> = video.into_iter().chain([audio]).collect();
    // Audio copy is served for AAC, AC-3, E-AC-3, Opus, MP3 and FLAC (their sample entries are measured against the reference);
    // DTS and TrueHD are served only decoded.
    if !matches!(
        probe.streams.get(audio).map(|s| &s.codec),
        Some(
            &sme_media::codec::CodecId::Aac
                | &sme_media::codec::CodecId::Ac3
                | &sme_media::codec::CodecId::Eac3
                | &sme_media::codec::CodecId::Opus
                | &sme_media::codec::CodecId::Mp3
                | &sme_media::codec::CodecId::Flac
        )
    ) && !(plan.audio_decoded
        && probe.streams.get(audio).is_some_and(|s| {
            s.codec == sme_media::codec::CodecId::Dts
                || (s.codec == sme_media::codec::CodecId::TrueHd
                    && probe.format.container == Container::Matroska
                    && !plan.video_encoded
                    && !plan.ts_output)
        }))
    {
        return Err(RemuxOutcome::NotRun(
            "an audio codec other than AAC, AC-3, E-AC-3, Opus, MP3 and FLAC".to_owned(),
        ));
    }
    // Only H.264, HEVC, VP9 and AV1 video are served: other codecs' sample entries are not rewritten as the reference does (T41d, T43).
    if video.is_some_and(|video| {
        !matches!(
            probe.streams.get(video).map(|s| &s.codec),
            Some(&sme_media::codec::CodecId::H264 | &sme_media::codec::CodecId::Hevc)
        ) && !(plan.vp9
            && probe
                .streams
                .get(video)
                .is_some_and(|s| s.codec == sme_media::codec::CodecId::Vp9))
            && !(plan.av1
                && probe
                    .streams
                    .get(video)
                    .is_some_and(|s| s.codec == sme_media::codec::CodecId::Av1))
    }) {
        return Err(RemuxOutcome::NotRun(
            "a video codec other than H.264, HEVC, VP9 and AV1".to_owned(),
        ));
    }
    let ts_input = matches!(probe.format.container, Container::MpegTs { .. });
    let ts_aac = ts_input
        && probe
            .streams
            .get(audio)
            .is_some_and(|stream| stream.codec == sme_media::codec::CodecId::Aac);
    if ts_aac && !plan.ts_output && !plan.aac_filter {
        return Err(RemuxOutcome::NotRun(
            "TS AAC to MP4 requires an explicit -bsf:a aac_adtstoasc".to_owned(),
        ));
    }
    if plan.aac_filter && !ts_aac {
        return Err(RemuxOutcome::NotRun(
            "the AAC ADTS filter requires a TS AAC stream".to_owned(),
        ));
    }
    if ts_aac && !plan.ts_output && !plan.audio_decoded {
        let budget = analysis_budget.map_err(|reason| RemuxOutcome::NotRun(reason.to_owned()))?;
        if budget != Budget::default() {
            let measured =
                sme_media::probe::probe_with_budget(&mut source, budget).map_err(|e| not_run("TS AAC analysis", &e))?;
            let report =
                || RemuxOutcome::NotRun("the requested TS analysis did not find the mapped AAC stream".to_owned());
            let stream = probe.streams.get_mut(audio).ok_or_else(report)?;
            let analyzed = measured
                .streams
                .get(audio)
                .filter(|analyzed| {
                    analyzed.codec == stream.codec
                        && analyzed.ffprobe_extra.as_ref().and_then(|extra| extra.id)
                            == stream.ffprobe_extra.as_ref().and_then(|extra| extra.id)
                })
                .ok_or_else(report)?;
            stream.bit_rate = analyzed.bit_rate;
        }
    }
    let offset_us = input_offset_us(plan.offset, plan.start_us, &probe)?;
    // The container is read from the bytes, not the name (a `.mkv` that is an MP4 is run as an MP4).
    let mut payloads = MatroskaPayloads::default();
    let mut sample_bytes: Option<Box<dyn ByteSource>> = None;
    let (packets, setups): SourceAndSetups = if probe.format.container == Container::Flac {
        if !plan.audio_only || !plan.audio_decoded || plan.start_us.is_some() || offset_us != 0 {
            return Err(RemuxOutcome::NotRun(
                "a native FLAC line outside the audio-only transcode subset".to_owned(),
            ));
        }
        let (packets, init, private) = sme_media::remux::flac_source::FlacPacketSource::open(Box::new(source))
            .map_err(|e| not_run("packets", &e))?;
        let stream = probe
            .streams
            .get_mut(audio)
            .ok_or_else(|| RemuxOutcome::NotRun("no native FLAC track".to_owned()))?;
        stream.codec_private = private;
        (Box::new(packets), vec![(audio, init)])
    } else if probe.format.container == Container::Mp3 {
        if !plan.audio_only || !plan.audio_decoded || plan.ts_output {
            return Err(RemuxOutcome::NotRun(
                "standalone MP3 outside the audio-only fMP4 transcode".to_owned(),
            ));
        }
        let mut packets = Mp3PacketSource::open(&mut source).map_err(|e| not_run("MP3 packets", &e))?;
        if let Some(start_us) = plan.start_us {
            packets.seek(start_us).map_err(|e| not_run("MP3 seek", &e))?;
        }
        let init = packets.track_init();
        let shift = ticks_nearest(offset_us, init.timescale)
            .ok_or_else(|| RemuxOutcome::NotRun("an MP3 timestamp shift outside the sample clock".to_owned()))?;
        let packets = Shifted {
            inner: Box::new(packets),
            shifts: vec![(audio, shift)],
        };
        (Box::new(packets), vec![(audio, init)])
    } else if ts_input {
        let (packets, reader) = TsPacketSource::open(
            Box::new(source),
            &probe,
            &streams,
            plan.start_us,
            offset_us,
            plan.ts_output,
        )
        .map_err(|e| not_run("packets", &e))?;
        let setups = packets.track_setups().collect();
        sample_bytes = Some(Box::new(reader));
        (Box::new(packets), setups)
    } else if probe.format.container == Container::Matroska {
        let Some(video) = video else {
            return Err(RemuxOutcome::NotRun("an audio-only Matroska input".to_owned()));
        };
        // After a seek past EOF, the final HEVC fragment can differ even with a matching compressor name.
        if !plan.drop_metadata
            && !plan.video_encoded
            && probe
                .streams
                .get(video)
                .is_some_and(|stream| stream.codec == sme_media::codec::CodecId::Hevc)
            && let Some(seek) = plan.start_us.and_then(|us| u64::try_from(us).ok())
            && let Some(duration) = probe.format.duration.and_then(|duration| duration.in_units(1_000_000))
            && seek > duration
        {
            return Err(RemuxOutcome::NotRun(
                "Matroska HEVC seek past the input duration with metadata retained".to_owned(),
            ));
        }
        // The packet stream takes the probe's reader: it reads the clusters while the run asks for them.
        // An input `-ss` follows the demuxer's seek; the offset is added in the file's ticks.
        let replace_audio_entry = plan.audio_decoded
            && probe.streams.get(audio).is_some_and(|s| {
                matches!(
                    s.codec,
                    sme_media::codec::CodecId::Flac
                        | sme_media::codec::CodecId::TrueHd
                        | sme_media::codec::CodecId::Mp3
                )
            });
        let opened = if replace_audio_entry {
            open_remux_for_audio_transcode(
                Box::new(source),
                video,
                audio,
                plan.start_us,
                offset_us,
                restore_headers,
            )
        } else if restore_headers {
            open_remux_with_content_encodings(Box::new(source), video, audio, plan.start_us, offset_us)
        } else {
            open_matroska(Box::new(source), video, audio, plan.start_us, offset_us)
                .map(|opened| (opened, MatroskaPayloads::default()))
        }
        .map(|(opened, layout)| {
            payloads = layout;
            opened
        });
        match opened {
            Ok(opened) => opened,
            Err(e) => return Err(not_run("packets", &e)),
        }
    } else {
        let mut packets = match Mp4PacketSource::open(&mut source, &streams) {
            Ok(packets) => packets,
            Err(e) => return Err(not_run("packets", &e)),
        };
        // FFmpeg seeks its default stream: the video, or the audio when there is none (`av_find_default_stream_index`).
        if let Some(start_us) = plan.start_us
            && let Err(e) = packets.seek(video.unwrap_or(audio), start_us)
        {
            return Err(not_run("seek", &e));
        }
        let setups = packets.track_setups().to_vec();
        if offset_us == 0 {
            (Box::new(packets), setups)
        } else {
            // The offset is added in the input's time base: the track's time scale for video (rescaled with the
            // packets below when the muxer changes it), the sample rate for audio (`movenc.c` picks others otherwise).
            let mut shifts = Vec::new();
            for (stream, init) in &setups {
                let kept = match probe.streams.get(*stream) {
                    Some(s) if s.kind == StreamKind::Video => true,
                    Some(s) => s.sample_rate == Some(init.timescale),
                    None => false,
                };
                match ticks_nearest(offset_us, init.timescale).filter(|_| kept) {
                    Some(shift) => shifts.push((*stream, shift)),
                    None => return Err(RemuxOutcome::NotRun("a time scale the muxer changes".to_owned())),
                }
            }
            (
                Box::new(Shifted {
                    inner: Box::new(packets),
                    shifts,
                }),
                setups,
            )
        }
    };
    // `movenc.c`'s `mov_init`: a video time base below 10000 ticks per second is doubled until it reaches 10000, and the
    // packets are rescaled to it (exactly: the factor is a power of two). A QuickTime MOV at 600 is the usual case.
    let (packets, setups) = if probe.format.container == Container::Matroska || plan.video_encoded {
        (packets, setups)
    } else {
        let videos: Vec<usize> = (0..probe.streams.len())
            .filter(|&i| probe.streams.get(i).is_some_and(|s| s.kind == StreamKind::Video))
            .collect();
        scale_video_timescales(packets, setups, &videos)?
    };
    // FLAC from an MP4 with `-ss` at a rate below 16 kHz: the reference cuts the segments differently (measured,
    // 8 kHz; the other rates from 16 kHz up are identical), so the seek is left to it.
    if plan.start_us.is_some()
        && probe.format.container != Container::Matroska
        && probe.streams.get(audio).is_some_and(|s| {
            s.codec == sme_media::codec::CodecId::Flac && s.sample_rate.is_none_or(|rate| rate < 16_000)
        })
    {
        return Err(RemuxOutcome::NotRun("-ss on low-rate FLAC in an MP4".to_owned()));
    }
    // An `mp4a` entry says MPEG-4 audio, but MP3 and others hide behind it: the object type must be AAC (0x40), or
    // MPEG-1/2 audio (0x6B, 0x69) when the probe says the stream is MP3.
    let is_mp3 = probe
        .streams
        .get(audio)
        .is_some_and(|s| s.codec == sme_media::codec::CodecId::Mp3);
    if setups.iter().find(|(s, _)| *s == audio).is_some_and(|(_, init)| {
        init.sample_entry.get(4..8) == Some(b"mp4a".as_slice())
            && !match mp4a_object_type(&init.sample_entry) {
                Some(0x40) => true,
                Some(0x6B | 0x69) => is_mp3,
                _ => false,
            }
    }) {
        return Err(RemuxOutcome::NotRun("an mp4a entry that is not AAC".to_owned()));
    }
    // Output tracks in map order (video, audio), numbered from 1 as FFmpeg numbers its output streams.
    let mut tracks = Vec::new();
    for (position, &stream) in streams.iter().enumerate() {
        let Some((_, init)) = setups.iter().find(|(s, _)| *s == stream) else {
            return Err(RemuxOutcome::NotRun(
                "a mapped stream has no init description".to_owned(),
            ));
        };
        // `-tag:v hvc1` changes the sample entry's name; only an entry that already has it is copied as it is.
        // An `hev1` entry (parameter sets may be in the stream) is renamed `hvc1`; any other entry (H.264, ...) is not.
        let mut source_entry = init.sample_entry.clone();
        if plan.tag_hvc1 && Some(stream) == video {
            match source_entry.get(4..8) {
                Some(b"hvc1") => {}
                Some(b"hev1") => {
                    if let Some(name) = source_entry.get_mut(4..8) {
                        name.copy_from_slice(b"hvc1");
                    }
                }
                _ => {
                    return Err(RemuxOutcome::NotRun(
                        "-tag:v hvc1 on a sample entry that is not HEVC".to_owned(),
                    ));
                }
            }
        }
        if probe.format.container == Container::Matroska
            && !plan.drop_metadata
            && !plan.video_encoded
            && Some(stream) == video
            && let Some(video_stream) = probe.streams.get(stream)
        {
            copy_encoder_name(&mut source_entry, video_stream).map_err(|e| not_run("metadata", &e))?;
        }
        // The reference muxer writes the stream's bit rate into `btrt` and `esds`.
        // The reference writes `fiel` and `colr` from its own stream parameters, not the source's boxes.
        let init_entry = match probe.streams.get(stream).filter(|s| s.kind == StreamKind::Video) {
            Some(video_stream) => with_video_boxes(
                &source_entry,
                VideoEntryMeta {
                    h264: video_stream.codec == sme_media::codec::CodecId::H264,
                    progressive: video_stream.field_order == Some("progressive"),
                    colour: colour_numbers(
                        video_stream.color_primaries,
                        video_stream.color_transfer,
                        video_stream.color_space,
                    )
                    .map(|(p, t, m)| (p, t, m, video_stream.color_range == Some("pc"))),
                },
            ),
            None => source_entry.clone(),
        };
        let init_entry = with_hevc_array_completeness(&init_entry);
        // A Matroska E-AC-3 entry already carries the decoder's figure in its `btrt`; the `dec3` states only
        // the data rate in kb/s. An MP4 entry's boxes state the figure the reference's demuxer reads.
        let probe_rate = probe.streams.get(stream).and_then(|s| s.bit_rate);
        let stream_rate =
            if probe.format.container == Container::Matroska && init_entry.get(4..8) == Some(b"ec-3".as_slice()) {
                probe_rate
            } else {
                ac3_box_bit_rate(&init_entry).or(probe_rate)
            };
        // The reference's `btrt` for an MP4 E-AC-3 track is its demuxer's average of the sample sizes, not the `dec3`
        // rate (`mov_read_dec3` skips `data_rate`); the two agree at 48 kHz. At 44.1 kHz they differ and the engine's
        // average is not the reference's yet (192260 against 191559 b/s): left to the reference.
        if probe.format.container != Container::Matroska
            && init_entry.get(4..8) == Some(b"ec-3".as_slice())
            && stream_rate != probe_rate
        {
            return Err(RemuxOutcome::NotRun(
                "an MP4 E-AC-3 track whose dec3 rate is not its average rate".to_owned(),
            ));
        }
        let sample_entry = match stream_rate {
            Some(rate) => with_bit_rate(&init_entry, rate),
            None => init_entry.clone(),
        };
        let track_id = u32::try_from(position + 1).unwrap_or(u32::MAX);
        let init = TrackInit {
            track_id,
            sample_entry: with_es_id(&sample_entry, track_id),
            language: if plan.drop_metadata { *b"und" } else { init.language },
            ..init.clone()
        };
        tracks.extend(RunTrack::from_setups(&[(stream, init)]));
    }
    Ok(Prepared {
        probe,
        packets,
        sample_bytes,
        tracks,
        streams,
        payloads,
    })
}

/// Runs a plan using an injected clock: [`prepare`] (before any file is written), then the HLS run with periodic
/// progress blocks.
pub fn run_with_clock(plan: &RemuxPlan, clock: &dyn Clock) -> RemuxOutcome {
    run_with_resume(plan, clock, &mut Resume::default())
}

/// The packets and the byte source of a run whose audio is re-encoded.
type Transcoded = (Box<dyn PacketSource>, Box<dyn ByteSource>);

/// The shift the command line tool adds to every input time, in microseconds: minus the start time (and the `-ss`) without
/// `-copyts` ([`InputOffset`]), 0 otherwise.
pub(crate) fn input_offset_us(
    offset: InputOffset,
    start_us: Option<i64>,
    probe: &sme_media::probe::ProbeResult,
) -> Result<i64, RemuxOutcome> {
    Ok(match offset {
        InputOffset::None => 0,
        InputOffset::Start | InputOffset::StartAndSeek => {
            let seek = match offset {
                InputOffset::StartAndSeek => start_us.unwrap_or(0),
                _ => 0,
            };
            let Some(offset) = probe
                .format
                .start_time
                .and_then(|t| t.in_units(1_000_000))
                .and_then(|start| i64::try_from(start).ok())
                .and_then(|start| start.checked_add(seek))
                .and_then(i64::checked_neg)
            else {
                return Err(RemuxOutcome::NotRun("the input's start time is not known".to_owned()));
            };
            offset
        }
    })
}

/// How the audio's times reach the decoder: in samples for MP4/MOV, in ticks for Matroska.
pub(crate) fn source_timing(
    input: &Location,
    offset_us: i64,
    probe: &sme_media::probe::ProbeResult,
    audio: usize,
    payloads: &MatroskaPayloads,
) -> Result<SourceClock, RemuxOutcome> {
    if probe.format.container != Container::Matroska {
        // The packets were shifted in the audio's time scale, its sample rate (`prepare` refuses other scales).
        let rate = probe.streams.get(audio).and_then(|s| s.sample_rate).unwrap_or(0);
        let pts_shift = match offset_us {
            0 => 0,
            offset => ticks_nearest(offset, rate)
                .ok_or_else(|| RemuxOutcome::NotRun("an audio sample rate the shift cannot use".to_owned()))?,
        };
        return Ok(SourceClock {
            timing: SourceTiming::Samples,
            raw: None,
            pts_shift,
        });
    }
    let not_run = |what: &str, e: &dyn std::fmt::Display| RemuxOutcome::NotRun(format!("{what}: {e}"));
    let mut source = Input::open(input)
        .and_then(ReaderSource::new)
        .map_err(|e| not_run("cannot open the input", &e.kind()))?;
    let detailed = sme_media::matroska::probe::probe_detailed(&mut source).map_err(|e| not_run("probe", &e))?;
    let (Some(track), Some(stream)) = (detailed.tracks.get(audio), probe.streams.get(audio)) else {
        return Err(RemuxOutcome::NotRun("no Matroska audio track".to_owned()));
    };
    let rate = track.audio.as_ref().map_or(0, |a| a.sampling_frequency.round() as u128);
    // `matroskadec.c`: `initial_padding = av_rescale_q(CodecDelay, 1/1e9, 1/sample_rate)`, to nearest.
    let skip = (u128::from(track.codec_delay_ns) * rate + 500_000_000) / 1_000_000_000;
    // Undo the packet source's `av_rescale_delta` using its frame lengths for the mapped stream.
    let mux_duration = match stream.codec {
        sme_media::codec::CodecId::Ac3 => 1536,
        sme_media::codec::CodecId::Aac => 1024,
        sme_media::codec::CodecId::Mp3 => {
            if stream.sample_rate.is_some_and(|rate| rate >= 32_000) {
                1152
            } else {
                576
            }
        }
        sme_media::codec::CodecId::TrueHd => 40,
        _ => 0,
    };
    let timing = SourceTiming::Ticks {
        tick_ns: detailed.timestamp_scale,
        skip_samples: u32::try_from(skip)
            .map_err(|_| RemuxOutcome::NotRun("a codec delay that is too large".to_owned()))?,
        mux_duration,
    };
    // The audio track read a second time gives the blocks' own ticks (the packets carry sample counts).
    let reader = Input::open(input)
        .and_then(ReaderSource::new)
        .map_err(|e| not_run("cannot open the input", &e.kind()))?;
    let mut raw = sme_media::remux::mkv_source::MatroskaPacketStream::open(Box::new(reader), &detailed, &[audio])
        .map_err(|e| not_run("audio blocks", &e))?;
    if stream.codec == sme_media::codec::CodecId::Mp3 {
        raw.reject_discard_padding();
    }
    Ok(SourceClock {
        timing,
        raw: Some(payloads.wrap_packets(Box::new(raw))),
        // Matroska's offset is learnt from the first block (`offset_ticks`), which absorbs the shift.
        pts_shift: 0,
    })
}

/// Wraps the packets so the mapped audio stream is decoded and encoded to AC-3 or AAC, and gives the audio track the
/// sample entry of the encoded stream. Reads the first audio frames; [`RemuxOutcome::NotRun`] when the engine does not
/// reproduce the stream.
fn transcode_audio(
    plan: &RemuxPlan,
    probe: &sme_media::probe::ProbeResult,
    streams: &[usize],
    tracks: &mut [RunTrack],
    input: Transcoded,
    params: Ac3Encode,
    payloads: &MatroskaPayloads,
) -> Result<Transcoded, RemuxOutcome> {
    let not_run = |what: &str, e: &dyn std::fmt::Display| RemuxOutcome::NotRun(format!("{what}: {e}"));
    let Some(&audio) = streams.last() else {
        return Err(RemuxOutcome::NotRun("no audio stream to encode".to_owned()));
    };
    let Some(stream) = probe.streams.get(audio) else {
        return Err(RemuxOutcome::NotRun("no audio track".to_owned()));
    };
    let source = match stream.codec {
        sme_media::codec::CodecId::Ac3 | sme_media::codec::CodecId::Eac3 => SourceCodec::Ac3,
        sme_media::codec::CodecId::Dts => SourceCodec::Dts,
        sme_media::codec::CodecId::Mp3 if params.codec == OutputCodec::Eac3 => {
            return Err(RemuxOutcome::NotRun("MP3 source with E-AC-3 output".to_owned()));
        }
        sme_media::codec::CodecId::Mp3
            if matches!(
                probe.format.container,
                Container::Matroska | Container::Mp4 | Container::Mp3
            ) && plan.video_x264.is_none()
                && matches!(params.codec, OutputCodec::Ac3 | OutputCodec::Aac) =>
        {
            SourceCodec::Mp3
        }
        sme_media::codec::CodecId::TrueHd
            if stream.sample_rate == Some(48_000) && matches!(stream.channel_layout, Some("stereo" | "5.1(side)")) =>
        {
            SourceCodec::TrueHd
        }
        sme_media::codec::CodecId::TrueHd => {
            return Err(RemuxOutcome::NotRun(
                "TrueHD outside the 48 kHz stereo or 5.1 subset".to_owned(),
            ));
        }
        sme_media::codec::CodecId::Aac => SourceCodec::from_aac(stream, probe.format.container)
            .ok_or_else(|| RemuxOutcome::NotRun("an AAC source outside the plain LC transcode subset".to_owned()))?,
        sme_media::codec::CodecId::Flac => SourceCodec::from_flac(stream, probe.format.container)
            .ok_or_else(|| RemuxOutcome::NotRun("a FLAC stream outside the transcode subset".to_owned()))?,
        _ => {
            return Err(RemuxOutcome::NotRun(
                "an audio transcode of audio other than AAC-LC, AC-3, E-AC-3, DTS, MP3, TrueHD or FLAC".to_owned(),
            ));
        }
    };
    if let SourceCodec::Flac(format) = source
        && !plan.audio_only
        && params.codec == OutputCodec::Ac3
        && params.output_rate(format.sample_rate) != 48_000
    {
        return Err(RemuxOutcome::NotRun(
            "video-copy AC-3 HLS from FLAC outside the measured 48 kHz muxing path".to_owned(),
        ));
    }
    if plan.audio_only && !matches!(source, SourceCodec::Flac(_)) && probe.format.container != Container::Mp3 {
        return Err(RemuxOutcome::NotRun(
            "an audio-only transcode source other than FLAC or MP3".to_owned(),
        ));
    }
    if params.codec == OutputCodec::Eac3 && (plan.video_x264.is_some() || plan.config.make_non_negative) {
        return Err(RemuxOutcome::NotRun(
            "E-AC-3 output needs the HLS copy-video clock".to_owned(),
        ));
    }
    let params = Ac3Encode { source, ..params };
    let (packets, mut real) = input;
    let ticks: Vec<(usize, u64)> = tracks.iter().map(|t| (t.stream, u64::from(t.init.timescale))).collect();
    let offset_us = input_offset_us(plan.selection().offset, plan.start_us, probe)?;
    let mut clock = source_timing(&plan.input, offset_us, probe, audio, payloads)?;
    if source == SourceCodec::Mp3 {
        if probe.format.container == Container::Mp3 {
            let mut raw = Mp3PacketSource::open(real.as_mut()).map_err(|e| not_run("MP3 preflight packets", &e))?;
            clock.timing = raw.timing();
            validate_mp3_source(&mut raw, real.as_mut(), audio, SourceTiming::Samples)
                .map_err(|e| not_run("MP3 preflight", &e))?;
        } else if let Some(raw) = clock.raw.as_mut() {
            validate_mp3_source(raw.as_mut(), real.as_mut(), audio, clock.timing)
                .map_err(|e| not_run("MP3 preflight", &e))?;
            clock = source_timing(&plan.input, offset_us, probe, audio, payloads)?;
        } else {
            let mut reader = Input::open(&plan.input)
                .and_then(ReaderSource::new)
                .map_err(|e| not_run("MP3 preflight input", &e.kind()))?;
            let mut raw =
                Mp4PacketSource::open(&mut reader, &[audio]).map_err(|e| not_run("MP3 preflight packets", &e))?;
            validate_mp3_source(&mut raw, real.as_mut(), audio, clock.timing)
                .map_err(|e| not_run("MP3 preflight", &e))?;
        }
    } else if source == SourceCodec::TrueHd {
        let (
            SourceTiming::Ticks {
                tick_ns: 1_000_000,
                skip_samples: 0,
                ..
            },
            Some(raw),
        ) = (clock.timing, clock.raw.as_mut())
        else {
            return Err(RemuxOutcome::NotRun(
                "TrueHD outside the 1 ms Matroska clock without codec delay".to_owned(),
            ));
        };
        validate_truehd_source(raw.as_mut(), real.as_mut(), params.channels)
            .map_err(|e| not_run("TrueHD preflight", &e))?;
        clock = source_timing(&plan.input, offset_us, probe, audio, payloads)?;
    }
    // The TS packet source keeps the transport's clock on this fMP4 line. Add its origin to the requested seek.
    let origin_us = if plan.copyts
        && plan.start_us.is_some()
        && matches!(probe.format.container, Container::Mp3 | Container::MpegTs { .. })
    {
        -input_offset_us(InputOffset::Start, None, probe)?
    } else {
        0
    };
    let trim_us = trim_start_us(plan.start_us, plan.copyts, origin_us).map_err(|e| not_run("audio transcode", &e))?;
    let (mut source, overlay) = Ac3TranscodeSource::open(packets, audio, real, ticks, params, trim_us, clock)
        .map_err(|e| not_run("AC-3 transcode", &e))?;
    let video_time_base = tracks
        .first()
        .filter(|track| track.stream != audio)
        .map(|track| track.time_base);
    if params.codec == OutputCodec::Eac3 {
        source
            .prepare_eac3_init(plan.config.hls_time_us, video_time_base)
            .map_err(|e| not_run("E-AC-3 transcode", &e))?;
    } else if params.codec == OutputCodec::Ac3
        && plan.start_us.is_some()
        && plan.video_x264.is_none()
        && plan.config.fragment_mode == FragmentMode::Discontinuous
        && let Some(video_time_base) = video_time_base
    {
        source
            .check_ac3_init(plan.config.hls_time_us, video_time_base)
            .map_err(|e| not_run("AC-3 transcode", &e))?;
    }
    let (Some(entry), Some(rate)) = (source.sample_entry(), source.bit_rate()) else {
        return Err(RemuxOutcome::NotRun("no encoded audio".to_owned()));
    };
    let Some(track) = tracks.iter_mut().find(|t| t.stream == audio) else {
        return Err(RemuxOutcome::NotRun("no audio track".to_owned()));
    };
    track.init.sample_entry = with_es_id(&with_bit_rate(entry, u64::from(rate)), track.init.track_id);
    track.init.timescale = source.sample_rate();
    track.time_base = sme_media::probe::Rational {
        num: 1,
        den: u64::from(source.sample_rate()),
    };
    Ok((Box::new(source), Box::new(overlay)))
}

/// The `avcC` payload of an `avc1` sample entry (the child boxes start after the 78 bytes of visual sample entry fields).
#[cfg(feature = "gpl")]
fn avcc_of(entry: &[u8]) -> Option<&[u8]> {
    let mut at = 8 + 78;
    while let Some(size) = entry.get(at..at + 4) {
        let size = usize::try_from(u32::from_be_bytes(size.try_into().ok()?)).ok()?;
        if size < 8 {
            return None;
        }
        if entry.get(at + 4..at + 8)? == b"avcC" {
            return entry.get(at + 8..at.checked_add(size)?);
        }
        at = at.checked_add(size)?;
    }
    None
}

/// The real frame rate the reference's MP4/MOV demuxer estimates for a video track that states none (VID-04,
/// `sme_media::rfps`): from the decode times of the track's first samples as the header gives them. `None` when the
/// estimate finds none (the reference then estimates again from the packets it analyses, which is not modelled).
#[cfg(feature = "gpl")]
fn estimated_real_rate(plan: &RemuxPlan, video: usize) -> Result<Option<sme_media::probe::Rational>, RemuxOutcome> {
    let not_run = |what: &str, e: &dyn std::fmt::Display| RemuxOutcome::NotRun(format!("{what}: {e}"));
    let mut source = Input::open(&plan.input)
        .and_then(ReaderSource::new)
        .map_err(|e| not_run("cannot open the input", &e.kind()))?;
    let packets = Mp4PacketSource::open(&mut source, &[video]).map_err(|e| not_run("packets", &e))?;
    let (Some(times), Some(timescale)) = (
        packets.header_times(video),
        packets.track_setups().first().map(|(_, init)| init.timescale),
    ) else {
        return Ok(None);
    };
    Ok(sme_media::rfps::header_estimate(times, 1, timescale))
}

/// Wraps the packets so the mapped video stream is decoded, filtered and encoded with libx264 (VID-02b), and gives the
/// video track the encoded stream's sample entry and time scale. Decodes until the encoder is open; [`RemuxOutcome::NotRun`]
/// when the engine does not reproduce the stream (decided before any output exists).
#[cfg(feature = "gpl")]
fn transcode_video(
    probe: &sme_media::probe::ProbeResult,
    streams: &[usize],
    tracks: &mut [RunTrack],
    packets: Box<dyn PacketSource>,
    input: Box<dyn ByteSource>,
    plan: &RemuxPlan,
    request: &crate::video_encode::X264Request,
) -> Result<Transcoded, RemuxOutcome> {
    use sme_media::remux::video_transcode::{VideoParams, VideoTranscodeSource, guess_frame_rate};
    let not_run = |what: &str| RemuxOutcome::NotRun(what.to_owned());
    let Some(&video) = streams.first() else {
        return Err(not_run("no video stream to encode"));
    };
    let Some(info) = probe.streams.get(video).filter(|s| s.kind == StreamKind::Video) else {
        return Err(not_run("no video stream to encode"));
    };
    // The first served shape: H.264, 8-bit 4:2:0, progressive, no side data (rotation, HDR, Dolby Vision: VID-02b).
    if info.codec != sme_media::codec::CodecId::H264
        || info.pix_fmt.as_deref() != Some("yuv420p")
        || info.field_order != Some("progressive")
        || info.bits_per_raw_sample.is_some_and(|b| b != 8)
        || !info.side_data.is_empty()
    {
        return Err(not_run(
            "a video stream other than progressive 8-bit 4:2:0 H.264 without side data",
        ));
    }
    let rate = |q: Option<sme_media::probe::Rational>| q.map(|q| (q.num, q.den));
    // An MP4/MOV whose `stts` durations vary states no real rate; FFmpeg estimates one from the first packets (VID-04).
    let real = match info.r_frame_rate {
        None if probe.format.container != Container::Matroska => estimated_real_rate(plan, video)?,
        stated => stated,
    };
    let Some(frame_rate) = guess_frame_rate(rate(real), rate(info.avg_frame_rate)) else {
        return Err(not_run("a frame rate the engine does not guess as FFmpeg does"));
    };
    let Some(track) = tracks.iter().find(|t| t.stream == video) else {
        return Err(not_run("no video track"));
    };
    let Some(avcc) = avcc_of(&track.init.sample_entry) else {
        return Err(not_run("an H.264 track without avcC"));
    };
    let decoder =
        crate::x264_line::H264Decoder::open(avcc).map_err(|e| RemuxOutcome::NotRun(format!("decoder: {e}")))?;
    let ticks: Vec<(usize, u64)> = tracks.iter().map(|t| (t.stream, u64::from(t.init.timescale))).collect();
    // `ffmpeg_demux.c`: with `-copyts` the trim starts at the `-ss` plus the input's start time; without it the packets
    // already moved back by both, so it starts at zero.
    let trim_start_us = match plan.start_us {
        None => None,
        Some(_) if !plan.copyts => Some(0),
        Some(start_us) => {
            let Some(start) = probe
                .format
                .start_time
                .and_then(|t| t.in_units(1_000_000))
                .and_then(|t| i64::try_from(t).ok())
            else {
                return Err(not_run("the input's start time is not known"));
            };
            Some(start.saturating_add(start_us))
        }
    };
    let params = VideoParams {
        stream: video,
        filters: request.filters.clone(),
        force_key_frames: request.force_key_frames,
        frame_rate,
        trim_start_us,
        vscfr: plan.copyts,
    };
    let (source, overlay) = VideoTranscodeSource::open(
        packets,
        input,
        ticks,
        streams.to_vec(),
        params,
        Box::new(decoder),
        crate::x264_line::x264_factory(request),
    )
    .map_err(|e| RemuxOutcome::NotRun(format!("video transcode: {e}")))?;
    let Some(encoded) = source.track().cloned() else {
        return Err(not_run("no encoded video"));
    };
    let Some(track) = tracks.iter_mut().find(|t| t.stream == video) else {
        return Err(not_run("no video track"));
    };
    track.init.sample_entry = encoded.sample_entry;
    track.init.timescale = encoded.timescale;
    track.init.width = encoded.width;
    track.init.width_fraction = encoded.width_fraction;
    track.init.height = encoded.height;
    track.time_base = sme_media::probe::Rational {
        num: 1,
        den: u64::from(encoded.timescale),
    };
    Ok((Box::new(source), Box::new(overlay)))
}

/// The default build has no encoder: the route sends the line to the fallback, so this is never reached.
#[cfg(not(feature = "gpl"))]
fn transcode_video(
    _probe: &sme_media::probe::ProbeResult,
    _streams: &[usize],
    _tracks: &mut [RunTrack],
    _packets: Box<dyn PacketSource>,
    _input: Box<dyn ByteSource>,
    _plan: &RemuxPlan,
    _request: &crate::video_encode::X264Request,
) -> Result<Transcoded, RemuxOutcome> {
    Err(RemuxOutcome::NotRun("a video transcode needs the GPL build".to_owned()))
}

/// The demuxed samples are validated and retained before the run can write any outputs. Read entries in script
/// order so a failure in one file prevents opening the remaining files.
fn prepare_concat(plan: &RemuxPlan, options: crate::concat_input::Options) -> Result<Prepared, RemuxOutcome> {
    const MAX_PAYLOAD_BYTES: usize = 128 * 1024 * 1024;
    const MAX_PACKETS: usize = 262_144;
    let refuse = || RemuxOutcome::NotRun("concat inputs have incompatible stream descriptions or times".to_owned());
    let Location::File(script) = &plan.input else {
        return Err(refuse());
    };
    let (_, entries) = crate::concat_input::read_script(script, options).map_err(RemuxOutcome::NotRun)?;
    let mut first: Option<Prepared> = None;
    let mut samples = Vec::new();
    let mut packets = Vec::new();
    let mut last_end = [None; 2];
    let mut cursor_us = 0i64;
    for entry in entries {
        crate::concat_input::require_regular_file(&entry.path).map_err(RemuxOutcome::NotRun)?;
        let location = Location::File(entry.path);
        let selection = Selection {
            input: &location,
            offset: InputOffset::None,
            ..plan.selection()
        };
        let mut current = prepare_with_frame_prefixes(selection, false, Ok(Budget::default()))?;
        if !crate::concat_input::supported_transport(&current.probe) || current.tracks.len() != 2 {
            return Err(refuse());
        }
        if let Some(first) = &first
            && !first
                .tracks
                .iter()
                .zip(&current.tracks)
                .all(|(a, b)| a.stream == b.stream && a.init == b.init && a.time_base == b.time_base)
        {
            return Err(refuse());
        }
        let duration = entry
            .duration_us
            .or_else(|| {
                current
                    .probe
                    .format
                    .duration
                    .and_then(|time| time.in_units(1_000_000))
                    .and_then(|us| i64::try_from(us).ok())
            })
            .ok_or_else(refuse)?;
        let origin = current
            .probe
            .format
            .start_time
            .and_then(|time| time.in_units(1_000_000))
            .and_then(|us| i64::try_from(us).ok())
            .ok_or_else(refuse)?;
        // `concat_read_packet`: the file starts at the preceding declared durations, less its own in-point.
        let delta = cursor_us.checked_sub(origin).ok_or_else(refuse)?;
        cursor_us = cursor_us.checked_add(duration).ok_or_else(refuse)?;
        let mut source = current.sample_bytes.take().ok_or_else(refuse)?;
        while let Some(mut packet) = current
            .packets
            .next_packet()
            .map_err(|error| RemuxOutcome::NotRun(error.to_string()))?
        {
            let (index, track) = current
                .tracks
                .iter()
                .enumerate()
                .find(|(_, track)| track.stream == packet.stream)
                .ok_or_else(refuse)?;
            let shift = ticks_nearest(delta, track.init.timescale).ok_or_else(refuse)?;
            packet.dts = packet.dts.checked_add(shift).ok_or_else(refuse)?;
            packet.pts = Some(packet.pts.and_then(|pts| pts.checked_add(shift)).ok_or_else(refuse)?);
            let end_time = last_end.get_mut(index).ok_or_else(refuse)?;
            if end_time.is_some_and(|end| packet.dts < end) {
                return Err(refuse());
            }
            *end_time = Some(packet.dts.checked_add(i64::from(packet.duration)).ok_or_else(refuse)?);
            let offset = samples.len();
            let end = offset
                .checked_add(packet.data.size as usize)
                .filter(|&end| end <= MAX_PAYLOAD_BYTES)
                .ok_or_else(refuse)?;
            if packets.len() >= MAX_PACKETS {
                return Err(refuse());
            }
            samples.resize(end, 0);
            source
                .read_exact_at(packet.data.offset, samples.get_mut(offset..end).ok_or_else(refuse)?)
                .map_err(|error| RemuxOutcome::NotRun(error.to_string()))?;
            packet.data.offset = offset as u64;
            packets.push(packet);
        }
        if first.is_none() {
            first = Some(current);
        }
    }
    let mut prepared = first.ok_or_else(refuse)?;
    prepared.packets = Box::new(ConcatPackets(packets.into_iter()));
    prepared.sample_bytes = Some(Box::new(
        ReaderSource::new(std::io::Cursor::new(samples)).map_err(|_| refuse())?,
    ));
    prepared.probe.format.start_time = Some(sme_media::probe::TimeValue::new(0, 1_000_000));
    Ok(prepared)
}

struct ConcatPackets(std::vec::IntoIter<Packet>);

impl PacketSource for ConcatPackets {
    fn next_packet(&mut self) -> sme_media::malformed::Result<Option<Packet>> {
        Ok(self.0.next())
    }
}

/// [`run_with_clock`] that keeps in `resume` what was written, for a hand-over to the fallback after a failure (S31).
pub fn run_with_resume(plan: &RemuxPlan, clock: &dyn Clock, resume: &mut Resume) -> RemuxOutcome {
    run_hls_job(plan, clock, resume, false)
}

/// Runs a CLI HLS job, including `q`, `p` and `u` on a redirected Linux input pipe when stdin is enabled.
pub fn run_cli(plan: &RemuxPlan, resume: &mut Resume) -> RemuxOutcome {
    run_hls_job(plan, &SystemClock::default(), resume, plan.stdin)
}

fn run_hls_job(plan: &RemuxPlan, clock: &dyn Clock, resume: &mut Resume, read_stdin: bool) -> RemuxOutcome {
    let not_run = |what: &str, e: &dyn std::fmt::Display| RemuxOutcome::NotRun(format!("{what}: {e}"));
    let open = || Input::open(&plan.input).and_then(ReaderSource::new);
    let Prepared {
        probe,
        mut packets,
        sample_bytes,
        mut tracks,
        streams,
        payloads,
    } = match if let Some(options) = plan.concat {
        prepare_concat(plan, options)
    } else {
        prepare_with_frame_prefixes(
            plan.selection(),
            plan.ts.is_none() && plan.video_x264.is_none(),
            plan.analysis_budget,
        )
    } {
        Ok(prepared) => prepared,
        Err(outcome) => return outcome,
    };
    resume.ts_seek_origin_us = if sample_bytes.is_some() {
        probe
            .format
            .start_time
            .and_then(|start| start.in_units(1_000_000))
            .and_then(|start| i64::try_from(start).ok())
            .and_then(|start| start.checked_sub(seek_bias_us(&probe)))
    } else {
        None
    };
    let mut config = plan.config.clone();
    config.tracks = streams.clone();
    let input: Box<dyn ByteSource> = match sample_bytes {
        Some(samples) => samples,
        None => match open() {
            Ok(input) => Box::new(input),
            Err(e) => return not_run("cannot open the input", &e.kind()),
        },
    };
    let mut input = match payloads.wrap_bytes(input) {
        Ok(input) => input,
        Err(e) => return not_run("Matroska payloads", &e),
    };
    if let Some(params) = plan.audio_ac3 {
        match transcode_audio(plan, &probe, &streams, &mut tracks, (packets, input), params, &payloads) {
            Ok((source, overlay)) => {
                packets = source;
                input = overlay;
            }
            Err(outcome) => return outcome,
        }
    }
    if let Some(request) = &plan.video_x264 {
        match transcode_video(&probe, &streams, &mut tracks, packets, input, plan, request) {
            Ok((source, overlay)) => {
                packets = source;
                input = overlay;
            }
            Err(outcome) => return outcome,
        }
    }
    if let Some(ProgressTarget::File(path)) = &plan.progress
        && let Err(e) = std::fs::File::create(path)
    {
        return RemuxOutcome::Failed(format!("cannot create the progress file: {}", e.kind()));
    }
    let mut sink = FileSink::new(&plan.playlist);
    let reader = if read_stdin { piped_stdin() } else { None };
    let keyboard_enabled = reader.is_some();
    let start = clock.elapsed();
    let mut keyboard = Keyboard::new(reader, start, plan.stats_period);
    let mut last_progress = start;
    let mut progress = Progress::new(&streams, plan.copyts, !plan.audio_only);
    let mut accepted_packet = false;
    let mut accepted_video = 0;
    let mut listener = |video_packets: u64, packet, time_base| {
        if accepted_packet && keyboard_enabled && keyboard.check(clock, plan.stats_period).is_break() {
            if plan.info {
                eprintln!("\n\n[q] command received. Exiting.\n");
            }
            return Ok(ControlFlow::Break(()));
        }
        accepted_packet = true;
        if let Some(target) = &plan.progress {
            let now = keyboard.active_elapsed(clock.elapsed());
            if now.saturating_sub(last_progress) >= plan.stats_period {
                let text = progress.block(accepted_video, now.saturating_sub(start));
                write_progress_block(target, &text).map_err(sme_media::remux::run::RunError::Sink)?;
                last_progress = now;
            }
            progress.observe(packet, time_base);
            accepted_video = video_packets;
        }
        Ok(ControlFlow::Continue(()))
    };
    if let Some(ts) = plan.ts {
        let ts_tracks = match ts_tracks(ts, &probe, &tracks) {
            Ok(ts_tracks) => ts_tracks,
            Err(outcome) => return outcome,
        };
        let run = run_hls_ts_controlled(
            input.as_mut(),
            packets.as_mut(),
            ts_tracks,
            &config,
            ts.max_delay_us,
            &mut sink,
            &mut listener,
        );
        return finish(plan, run);
    }
    let run = run_hls_controlled(
        input.as_mut(),
        packets.as_mut(),
        &tracks,
        &config,
        &mut sink,
        &mut listener,
        resume,
    );
    finish(plan, run)
}

/// The outcome of a run: the final progress block after a finished one.
fn finish(
    plan: &RemuxPlan,
    run: Result<sme_media::remux::run::RunOutcome, sme_media::remux::run::RunError>,
) -> RemuxOutcome {
    match run {
        Ok(outcome) => {
            if let Some(target) = &plan.progress
                && let Err(e) = write_progress(target, outcome.video_packets)
            {
                return RemuxOutcome::Failed(format!("cannot write the progress report: {}", e.kind()));
            }
            RemuxOutcome::Done
        }
        Err(e) => RemuxOutcome::Failed(e.to_string()),
    }
}

/// The MPEG-TS descriptions of the output tracks (TS-05), checked before anything is written: H.264 or HEVC video with
/// the filter the command names (if any) matching its codec, AAC/AC-3/E-AC-3 audio whose ticks the 90 kHz rescale
/// reproduces (MP4: the sample rate as the time scale; Matroska: a rate in whole kHz, where `av_rescale_delta`'s
/// resynchronisation to the millisecond clock lands on the same tick).
fn ts_tracks(
    ts: TsPlan,
    probe: &sme_media::probe::ProbeResult,
    tracks: &[RunTrack],
) -> Result<Vec<TsTrack>, RemuxOutcome> {
    let not_run = |why: &str| RemuxOutcome::NotRun(why.to_owned());
    let mut out = Vec::new();
    for track in tracks {
        let mut ts_track = TsTrack::from_sample_entry(
            track.stream,
            track.time_base,
            &track.init.sample_entry,
            ts.explicit_bsf.is_some(),
        )
        .map_err(not_run)?;
        let stream = probe
            .streams
            .get(track.stream)
            .ok_or_else(|| not_run("a mapped stream the probe lacks"))?;
        match (ts_track.setup.codec, ts.explicit_bsf) {
            (TsCodec::H264, Some(true)) | (TsCodec::Hevc, Some(false)) => {
                return Err(not_run("a -bsf:v for another video codec"));
            }
            (TsCodec::H264 | TsCodec::Hevc, _) => {
                if matches!(probe.format.container, Container::MpegTs { .. }) {
                    // Annex B sources already have the reference’s start codes.
                    ts_track.video = None;
                    ts_track.setup.extradata = stream.codec_private.clone();
                }
            }

            _ => {
                let rate = stream.sample_rate.unwrap_or(0);
                let exact = match probe.format.container {
                    Container::Matroska => rate != 0 && rate % 1000 == 0,
                    // TS input at 44.1 kHz keeps its original packet clock for TS output.
                    Container::MpegTs { .. } if rate == 44_100 => {
                        track.time_base.num == 1 && track.time_base.den == 90_000
                    }
                    _ => u64::from(rate) == track.time_base.den && track.time_base.num == 1,
                };
                if !exact {
                    return Err(not_run("an audio time base the 90 kHz rescale does not reproduce"));
                }
            }
        }
        out.push(ts_track);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Packets from a list, for the wrappers' tests.
    struct Listed(std::collections::VecDeque<Packet>);

    impl PacketSource for Listed {
        fn next_packet(&mut self) -> sme_media::malformed::Result<Option<Packet>> {
            Ok(self.0.pop_front())
        }
    }

    fn listed(stream: usize, dts: i64, pts: i64, duration: u32) -> Packet {
        Packet {
            stream,
            dts,
            pts: Some(pts),
            duration,
            keyframe: true,
            data: sme_media::remux::session::ByteRange { offset: 0, size: 1 },
        }
    }

    #[test]
    fn scale_video_timescales_doubles_a_quicktime_600_to_19200() {
        let track = |timescale, handler| TrackInit {
            track_id: 1,
            handler,
            timescale,
            duration: 300,
            language: *b"und",
            width: 0,
            height: 0,
            width_fraction: 0,
            sample_entry: Vec::new(),
            edits: vec![
                sme_media::fmp4::init::Edit {
                    segment_duration: 10,
                    media_time: -1,
                    media_rate: 0x10000,
                },
                sme_media::fmp4::init::Edit {
                    segment_duration: 0,
                    media_time: 50,
                    media_rate: 0x10000,
                },
            ],
        };
        let setups = vec![
            (0, track(600, sme_media::fmp4::init::Handler::Video)),
            (1, track(48000, sme_media::fmp4::init::Handler::Audio)),
            (2, track(90000, sme_media::fmp4::init::Handler::Video)),
        ];
        let packets = Listed([listed(0, -50, 0, 25), listed(1, 0, 0, 1024), listed(2, 0, 3003, 3003)].into());
        let (mut packets, setups) = scale_video_timescales(Box::new(packets), setups, &[0, 2]).expect("scaled");
        let video = &setups.first().expect("video").1;
        assert_eq!((video.timescale, video.duration), (19200, 300 * 32));
        assert_eq!(
            video.edits.iter().map(|e| e.media_time).collect::<Vec<_>>(),
            vec![-1, 1600]
        );
        // Audio, and video already at 10000 or more, keep their scale.
        assert_eq!(setups.get(1).map(|(_, t)| t.timescale), Some(48000));
        assert_eq!(setups.get(2).map(|(_, t)| t.timescale), Some(90000));
        let next = |p: &mut Box<dyn PacketSource>| p.next_packet().expect("packet").expect("some");
        let first = next(&mut packets);
        assert_eq!((first.dts, first.pts, first.duration), (-1600, Some(0), 800));
        assert_eq!(next(&mut packets).duration, 1024);
        assert_eq!(next(&mut packets).duration, 3003);
    }

    #[test]
    fn ss_micros_reads_seconds_and_clock_forms() {
        assert_eq!(ss_micros("0"), Some(0));
        assert_eq!(ss_micros("7"), Some(7_000_000));
        assert_eq!(ss_micros("7.5"), Some(7_500_000));
        assert_eq!(ss_micros("0.1"), Some(100_000));
        assert_eq!(ss_micros("00:00:01.000"), Some(1_000_000));
        assert_eq!(ss_micros("1:02:03.25"), Some(3_723_250_000));
        assert_eq!(ss_micros("02:03"), Some(123_000_000));
        assert_eq!(
            ss_micros("1.1234567"),
            Some(1_123_456),
            "digits after the sixth are ignored"
        );
        for bad in [
            "",
            "-1",
            "+1",
            "1e3",
            "1:2:3:4",
            "1::2",
            ":1",
            "1:",
            "5s",
            "100ms",
            "1.2.3",
            "1.x",
            "12345678901234567",
        ] {
            assert_eq!(ss_micros(bad), None, "{bad:?}");
        }
        // 16 bytes are read, 17 are not.
        assert_eq!(ss_micros("1234567890.12345"), Some(1_234_567_890_123_450));
        assert_eq!(ss_micros("1234567890.123456"), None);
    }

    #[test]
    fn micros_reads_plain_seconds_only() {
        assert_eq!(micros("6"), Some(6_000_000));
        assert_eq!(micros("6.5"), Some(6_500_000));
        assert_eq!(micros("0.000001"), Some(1));
        for bad in ["", ".5", "1:00", "6.1234567", "-1", "6s"] {
            assert_eq!(micros(bad), None, "{bad}");
        }
    }
}
