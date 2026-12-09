// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The route decision (CLI-01, E-06): is a parsed command one of the families `sme` handles (probing of MKV/WebM and
//! MP4/MOV, direct-stream remux to HLS with fMP4 segments, progressive fragmented MP4 copy), or does it go to the fallback
//! (E-03)?
//! Never guesses: every option, value and shape is matched against an allow-list and anything else is
//! `Fallback` with the first reason found.

use crate::args::{CommandLine, Input, MapSource, Opt, OptValue, Output, ParseError, Program, parse_with_program};
use crate::input::{Location, locate, output_path, progress_target, whitelist};
use crate::stream_spec::{StreamSpec, StreamType};
use sme_media::remux::ac3_transcode::OutputCodec;
use sme_media::subtitles::charset::Charset;
use std::fmt;

/// A family of commands the first slice handles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Family {
    /// `ffprobe` JSON probe of a supported input (R1.3 §5.1).
    Probe,
    /// Jellyfin's keyframe probe: `ffprobe -fflags +genpts -v error -skip_frame nokey -show_entries ... -select_streams v
    /// -of csv <file>` answered from the index of an MP4 or Matroska file (CLI-07, V13).
    KeyframeProbe,
    /// Direct-stream remux to HLS with fMP4 segments, video and audio copied (R1.3 §6).
    DirectStreamHls,
    /// Progressive remux to one fragmented MP4, video and audio copied (Jellyfin's progressive direct play).
    ProgressiveMp4,
    /// A text subtitle file converted to SubRip, `-y [-sub_charenc <charset>] -i <file> -c:s srt <out>.srt`.
    SubtitleToSrt,
    /// A loopback HTTP fingerprint cut to a single mono PCM WAV file.
    WavCut,
    /// Text subtitle tracks of a Matroska file copied to their own files, `-y -i <file> (-map 0:N -an -vn -c:s copy
    /// -flush_packets 1 <out>)+`.
    SubtitleExtract,
    /// One text subtitle track re-encoded, `-y -i <file> -map 0:N -c:s webvtt|subrip|ass -f webvtt|srt|ass <out>`
    /// (Stratos's embedded subtitle line).
    SubtitleEncode,
    /// Matroska attachments extracted by explicit stream index (`(-dump_attachment:IDX <path>)+ -i <file>
    /// [-t 0 -f null null]`, SUB-05).
    AttachmentDump,
}

/// Why a command goes to the fallback.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FallbackReason {
    /// The arguments did not parse.
    Parse(ParseError),
    /// An option outside the family's allow-list.
    UnsupportedOption(String),
    /// An allowed option with a value outside the allow-list.
    UnsupportedValue {
        /// Option name.
        option: String,
        /// The value as written (or a short description of it).
        value: String,
    },
    /// An input whose extension is not MKV/WebM/MKA or MP4/M4A/MOV, or standard input.
    UnsupportedInput(String),
    /// An output that is not an `.m3u8` playlist.
    UnsupportedOutput(String),
    /// More or fewer inputs or outputs than the family has.
    WrongFileCount,
    /// A remux that does not copy video and audio (or audio only with `-vn`).
    NotAllCopy,
    /// A required option is missing.
    Missing(&'static str),
    /// An argument is not valid UTF-8, so it cannot be parsed (it still reaches the fallback unchanged).
    NotUtf8,
}

impl FallbackReason {
    /// A short stable code without the arguments, for `SME_REPORT` (which holds no paths or arguments in clear text).
    pub fn code(&self) -> &'static str {
        match self {
            Self::Parse(_) => "parse",
            Self::UnsupportedOption(_) => "unsupported_option",
            Self::UnsupportedValue { .. } => "unsupported_value",
            Self::UnsupportedInput(_) => "unsupported_input",
            Self::UnsupportedOutput(_) => "unsupported_output",
            Self::WrongFileCount => "wrong_file_count",
            Self::NotAllCopy => "not_all_copy",
            Self::Missing(_) => "missing_option",
            Self::NotUtf8 => "not_utf8",
        }
    }
}

impl Family {
    /// The family's name in `SME_REPORT`.
    pub fn report_name(self) -> &'static str {
        match self {
            Self::Probe => "probe",
            Self::KeyframeProbe => "keyframe-probe",
            Self::DirectStreamHls => "hls-direct",
            Self::ProgressiveMp4 => "progressive-mp4",
            Self::SubtitleToSrt => "subtitle-srt",
            Self::WavCut => "wav-cut",
            Self::SubtitleExtract => "subtitle-extract",
            Self::SubtitleEncode => "subtitle-encode",
            Self::AttachmentDump => "attachment-dump",
        }
    }
}

impl FallbackReason {
    /// The `SME_REPORT` reason: the code, for a `parse` fallback where parsing stopped (`parse: unknown option -x`), and
    /// for an unsupported option or value the option (`unsupported_value: -hls_segment_type`). Option names
    /// only, never values or paths.
    pub fn report_text(&self) -> String {
        match self {
            Self::Parse(err) => format!("{}: {}", self.code(), err.stopped_at()),
            Self::UnsupportedOption(name) | Self::UnsupportedValue { option: name, .. } => {
                format!("{}: {}", self.code(), crate::args::reported_option(name))
            }
            // What kind of output it is, never its path (Stratos's `unsupported_output` with 0.1.14).
            Self::UnsupportedOutput(url) => format!("{}: {}", self.code(), output_kind(url)),
            _ => self.code().to_owned(),
        }
    }
}

impl fmt::Display for FallbackReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Parse(err) => write!(f, "does not parse: {err}"),
            Self::UnsupportedOption(name) => write!(f, "option {name:?} is not in the slice"),
            Self::UnsupportedValue { option, value } => {
                let safe = crate::input::format_url_for_output(value);
                write!(f, "value {safe:?} of option {option:?} is not in the slice")
            }
            Self::UnsupportedInput(url) => {
                let safe = crate::input::format_url_for_output(url);
                write!(f, "input {safe:?} is not in the slice")
            }
            Self::UnsupportedOutput(url) => {
                let safe = crate::input::format_url_for_output(url);
                write!(f, "output {safe:?} is not an HLS playlist")
            }
            Self::WrongFileCount => write!(f, "number of inputs or outputs is not the family's"),
            Self::NotAllCopy => write!(f, "not a pure copy of video and audio"),
            Self::Missing(what) => write!(f, "missing {what}"),
            Self::NotUtf8 => write!(f, "an argument is not UTF-8"),
        }
    }
}

/// The decision for one command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    /// SME handles the command in this family.
    Handled(Family),
    /// The whole command goes unchanged to the configured FFmpeg.
    Fallback(FallbackReason),
}

type Check = Result<(), FallbackReason>;

const PROBE_EXTENSIONS: &[&str] = &[
    "mkv", "webm", "mka", "mp4", "m4a", "m4v", "mov", "mp3", "flac", "ogg", "oga", "ogv", "opus", "spx", "wav", "aiff",
    "aif", "aifc", "wv", "caf", "tta", "ivf", "au", "snd", "w64", "sox", "sf", "ircam", "vag", "ast", "apm", "aud",
    "voc", "adx", "tun", "pcm", "c2", "mmf", "apc", "adp", "svag", "sol", "nist", "sph", "paf", "fap", "epaf", "pvf",
    "xa", "msf", "rsd", "dsf", "xwma", "qcp", "vqf", "vql", "vqe", "mpc", "ape", "tak", "ac3", "eac3", "ec3", "ts",
    "m2ts", "aac", "dts", "mpg", "mpeg", "vob", "ps",
];
const REMUX_EXTENSIONS: &[&str] = &["mkv", "webm", "mp4", "mov", "m4v", "m4a", "ts", "m2ts", "flac", "mp3"];
const LOG_LEVELS: &[&str] = &["quiet", "panic", "fatal", "error", "warning", "info"];
/// The highest audio stream number `-map 0:a:<n>` may name (a file has a handful; the limit bounds the work).
const MAX_AUDIO_INDEX: u32 = 256;
const SEGMENT_OPTIONS: &str = "movflags=+frag_discont+skip_sidx";
/// The `-movflags` of Jellyfin's progressive MP4 (`EncodingHelper.cs`, read only).
const PROGRESSIVE_MOVFLAGS: &str = "frag_keyframe+empty_moov+delay_moov";

pub(crate) fn text(opt: &Opt) -> &str {
    match &opt.value {
        OptValue::Text(t) | OptValue::Filter(t) => t,
        _ => "",
    }
}

pub(crate) fn unsupported(opt: &Opt) -> FallbackReason {
    FallbackReason::UnsupportedOption(opt.name.clone())
}

pub(crate) fn bad_value(opt: &Opt) -> FallbackReason {
    FallbackReason::UnsupportedValue {
        option: opt.name.clone(),
        value: text(opt).to_owned(),
    }
}

/// The gain of `-af volume=<n>` when it is a plain decimal number above 0 and up to 100 (`2`, `1.5`, `0.5`): what
/// `libavfilter/af_volume.c` evaluates once (`eval=once`), at the default `precision=float`. `None` for any other
/// expression, unit (`dB`), option or filter.
pub(crate) fn volume_gain(filter: &str) -> Option<f64> {
    let number = filter.strip_prefix("volume=")?;
    let (whole, fraction) = number.split_once('.').unwrap_or((number, "0"));
    let plain = |part: &str| !part.is_empty() && part.len() <= 9 && part.bytes().all(|b| b.is_ascii_digit());
    if !plain(whole) || !plain(fraction) {
        return None;
    }
    let value: f64 = number.parse().ok()?;
    (value > 0.0 && value <= 100.0).then_some(value)
}

fn is_digits(s: &str) -> bool {
    !s.is_empty() && s.len() <= 12 && s.bytes().all(|b| b.is_ascii_digit())
}

/// A byte or microsecond count as Jellyfin writes it: digits, optionally with a K, M or G suffix (`200M`).
fn is_size(s: &str) -> bool {
    let digits = s.strip_suffix(['K', 'M', 'G', 'k', 'm', 'g']).unwrap_or(s);
    is_digits(digits)
}

fn is_seconds(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 16
        && s.bytes().all(|b| b.is_ascii_digit() || b == b'.' || b == b':')
        && s.bytes().any(|b| b.is_ascii_digit())
}

/// Lower-case extension of a path or URL; a trailing `>` (the vectors' `<in.mkv>` placeholders) is ignored.
/// The kind of an output `sme` does not write, for `SME_REPORT`: its extension when it is not a playlist (letters and
/// digits only, at most 8), or which form of URL it is; never a path or a name.
fn output_kind(url: &str) -> String {
    let url = crate::input::format_url_for_output(url);
    let url = url.as_str();
    match extension(url) {
        Some(ext)
            if ext != "m3u8" && !ext.is_empty() && ext.len() <= 8 && ext.bytes().all(|b| b.is_ascii_alphanumeric()) =>
        {
            format!("extension .{ext}")
        }
        Some(ext) if ext != "m3u8" => "an extension that is not .m3u8".to_owned(),
        None => "no extension".to_owned(),
        Some(_) if url == "-" || url.starts_with("pipe:") => "a pipe".to_owned(),
        Some(_) if url.contains('|') => "a URL with '|'".to_owned(),
        Some(_) if url == "file:" || url.starts_with("file:") => "a file: URL the engine does not write".to_owned(),
        Some(_) => "a protocol other than file:".to_owned(),
    }
}

pub(crate) fn extension(url: &str) -> Option<String> {
    let name = url.rsplit(['/', '\\']).next()?.trim_end_matches('>');
    let (_, ext) = name.rsplit_once('.')?;
    Some(ext.to_ascii_lowercase())
}

/// A readable input: a local path or `file:` URL with a container extension, or a loopback `http://` URL (no
/// extension to look at; the container is read from the bytes) when the whitelist allows it. `whitelist` is the
/// command's `-protocol_whitelist`.
fn input_supported(url: &str, allowed: &[&str], whitelist: Option<&str>) -> Check {
    match locate(url, whitelist) {
        Some(Location::Http(_)) => Ok(()),
        Some(Location::File(path)) => match extension(&path) {
            Some(ext) if allowed.contains(&ext.as_str()) => Ok(()),
            _ => Err(FallbackReason::UnsupportedInput(url.to_owned())),
        },
        None => Err(FallbackReason::UnsupportedInput(url.to_owned())),
    }
}

/// Refuses a second copy of option `name`: FFmpeg takes the last `-protocol_whitelist`, `sme` does not choose which one
/// counts.
fn once(options: &[Opt], name: &str) -> Check {
    match options.iter().filter(|o| o.name == name).nth(1) {
        Some(again) => Err(unsupported(again)),
        None => Ok(()),
    }
}

/// A `-protocol_whitelist` value: protocol names separated by commas.
fn is_whitelist(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b',' | b'_'))
}

fn expect(opt: &Opt, ok: bool) -> Check {
    if ok { Ok(()) } else { Err(bad_value(opt)) }
}

fn probe_option(opt: &Opt) -> Check {
    let t = text(opt);
    match opt.name.as_str() {
        "v" | "loglevel" => expect(opt, LOG_LEVELS.contains(&t)),
        "threads" => expect(opt, is_digits(t)),
        "f" => expect(opt, t == "concat"),
        "safe" => expect(opt, matches!(t, "0" | "1")),
        "analyzeduration" | "probesize" => expect(opt, crate::probe_mode::budget_count(t).is_some()),
        "print_format" | "of" => expect(opt, matches!(t, "json" | "default")),
        "protocol_whitelist" => expect(opt, is_whitelist(t)),
        "show_streams" | "show_chapters" | "show_format" => Ok(()),
        _ => Err(unsupported(opt)),
    }
}

/// The `-show_entries` values of Jellyfin's keyframe probe, each given once.
const KEYFRAME_ENTRIES: [&str; 3] = ["format=duration", "stream=duration", "packet=pts_time,flags"];

/// True for exactly Jellyfin's keyframe probe line (V13): `-fflags +genpts`, `-skip_frame nokey`, the three
/// `-show_entries` of [`KEYFRAME_ENTRIES`], `-select_streams v`, `-of csv`, and optionally one `-v` level; any other
/// option, value or repeat makes it an ordinary probe command (which falls back, as csv output is not served there).
fn is_keyframe_probe(command: &CommandLine) -> bool {
    let mut entries = KEYFRAME_ENTRIES.to_vec();
    let (mut genpts, mut nokey, mut video, mut csv, mut level) = (false, false, false, false, false);
    for opt in &command.global {
        if opt.spec.is_some() {
            return false;
        }
        let seen = |flag: &mut bool, ok: bool| {
            let fresh = ok && !*flag;
            *flag = true;
            fresh
        };
        let good = match opt.name.as_str() {
            "fflags" => seen(&mut genpts, text(opt) == "+genpts"),
            "skip_frame" => seen(&mut nokey, text(opt) == "nokey"),
            "select_streams" => seen(&mut video, text(opt) == "v"),
            "of" | "print_format" => seen(&mut csv, text(opt) == "csv"),
            "v" | "loglevel" => seen(&mut level, LOG_LEVELS.contains(&text(opt))),
            "show_entries" => entries
                .iter()
                .position(|e| *e == text(opt))
                .map(|i| entries.remove(i))
                .is_some(),
            _ => false,
        };
        if !good {
            return false;
        }
    }
    genpts && nokey && video && csv && entries.is_empty()
}

/// The route of the keyframe probe: one local MP4 or Matroska input.
fn decide_keyframe_probe(command: &CommandLine) -> Route {
    let check = || -> Check {
        let [input] = command.inputs.as_slice() else {
            return Err(FallbackReason::WrongFileCount);
        };
        input_supported(&input.url, PROBE_EXTENSIONS, whitelist(&command.global))
    };
    match check() {
        Ok(()) => Route::Handled(Family::KeyframeProbe),
        Err(reason) => Route::Fallback(reason),
    }
}

fn decide_probe(command: &CommandLine) -> Route {
    if is_keyframe_probe(command) {
        return decide_keyframe_probe(command);
    }
    let check = || -> Check {
        for opt in &command.global {
            if opt.spec.is_some() {
                return Err(unsupported(opt));
            }
            probe_option(opt)?;
        }
        let [input] = command.inputs.as_slice() else {
            return Err(FallbackReason::WrongFileCount);
        };
        once(&command.global, "protocol_whitelist")?;
        let protocols = whitelist(&command.global);
        let concat = crate::concat_input::options(&command.global)
            .map_err(|_| FallbackReason::UnsupportedOption("f/safe".to_owned()))?;
        if concat.is_some() {
            crate::concat_input::script_location(&input.url, protocols)
                .ok_or_else(|| FallbackReason::UnsupportedInput(input.url.clone()))?;
        } else {
            input_supported(&input.url, PROBE_EXTENSIONS, protocols)
                .or_else(|reason| input_supported(&input.url, &["avi", "flv"], protocols).map_err(|_| reason))?;
        }
        let writer = command
            .global
            .iter()
            .rev()
            .find(|o| matches!(o.name.as_str(), "print_format" | "of"));
        let json = writer.is_some_and(|opt| text(opt) == "json");
        let shows = command.global.iter().any(|o| o.name.starts_with("show_"));
        if !json
            && command
                .global
                .iter()
                .rev()
                .find(|o| matches!(o.name.as_str(), "v" | "loglevel"))
                .is_some_and(|o| matches!(text(o), "quiet" | "panic" | "fatal" | "error" | "warning"))
            && input_supported(&input.url, &["ts", "m2ts"], whitelist(&command.global)).is_ok()
        {
            return Ok(());
        }
        if !json {
            return Err(FallbackReason::Missing("-print_format json"));
        }
        if !shows {
            return Err(FallbackReason::Missing("a -show_* option"));
        }
        Ok(())
    };
    match check() {
        Ok(()) => Route::Handled(Family::Probe),
        Err(reason) => Route::Fallback(reason),
    }
}

/// The kind a `-c:v` / `-c:a:0` / `-tag:v` option is about: video or audio, as a whole or its first stream.
fn track(opt: &Opt) -> Option<StreamType> {
    match opt.spec {
        Some(
            StreamSpec::TypeIndex(kind @ (StreamType::Video | StreamType::Audio), 0)
            | StreamSpec::Type(kind @ (StreamType::Video | StreamType::Audio)),
        ) => Some(kind),
        _ => None,
    }
}

/// Whether this is the ADTS filter for the mapped audio stream.
pub(crate) fn aac_adts_filter(opt: &Opt) -> bool {
    opt.name == "bsf" && track(opt) == Some(StreamType::Audio) && text(opt) == "aac_adtstoasc"
}

/// What the remux options say about the streams that are copied.
#[derive(Default)]
struct Copies {
    video: bool,
    audio: bool,
    no_video: bool,
    audio_copy_unspecified: bool,
    /// `-codec:a:0 ac3`, `eac3`, or `aac`: audio re-encoding on HLS.
    audio_ac3: bool,
    /// The re-encoding is to AAC.
    audio_aac: bool,
    /// `-profile:a aac_low`, which only the AAC encoder takes.
    profile: bool,
    /// `-ac` and `-ab` were given.
    channels: bool,
    bit_rate: bool,
    /// A single `-ar` for the mapped audio stream.
    sample_rate: Option<u32>,
    /// `-af volume=<n>`: Jellyfin's downmix boost.
    volume: bool,
    /// `-codec:v:0 libx264` (VID-02b, GPL build only).
    video_x264: bool,
    /// One of libx264's options or `-vf` was given (checked by `video_encode::X264Request`).
    x264_options: bool,
}

/// Reads the decimal rate for the single mapped HLS audio output.
pub(crate) fn hls_audio_rate(opt: &Opt) -> Option<u32> {
    if !matches!(
        opt.spec,
        None | Some(StreamSpec::Type(StreamType::Audio) | StreamSpec::TypeIndex(StreamType::Audio, 0))
    ) {
        return None;
    }
    let rate = text(opt);
    is_digits(rate).then(|| rate.parse().ok()).flatten()
}

fn remux_output_option(opt: &Opt, copies: &mut Copies) -> Check {
    let t = text(opt);
    match (opt.name.as_str(), &opt.value) {
        ("c" | "codec", _) => {
            match track(opt) {
                // Jellyfin's software line (VID-02b): only a build with the encoder serves it.
                Some(StreamType::Video) if t == "libx264" && crate::video_encode::LIBX264 => copies.video_x264 = true,
                Some(StreamType::Video) => {
                    expect(opt, t == "copy")?;
                    copies.video = true;
                }
                // The transcodes: Jellyfin's `-codec:a:0 ac3|eac3|aac -ac <n> -ab <b>`; the plan checks
                // the rest.
                Some(StreamType::Audio) if matches!(t, "ac3" | "eac3" | "aac") => {
                    expect(opt, !copies.audio_ac3)?;
                    copies.audio_ac3 = true;
                    copies.audio_aac = t == "aac";
                }
                Some(StreamType::Audio) => {
                    expect(opt, t == "copy")?;
                    copies.audio = true;
                }
                _ => return Err(unsupported(opt)),
            }
            Ok(())
        }
        ("ac", _) if opt.spec.is_none() => {
            copies.channels = true;
            expect(opt, matches!(t, "1" | "2" | "6"))
        }
        // Jellyfin's `-af volume=2` after a downmix: one `volume` filter with a plain number.
        ("af", OptValue::Filter(filter)) if opt.spec.is_none() => {
            expect(opt, volume_gain(filter).is_some() && !copies.volume)?;
            copies.volume = true;
            Ok(())
        }
        ("ar", _) => {
            let rate = hls_audio_rate(opt).ok_or_else(|| bad_value(opt))?;
            expect(opt, copies.sample_rate.is_none())?;
            copies.sample_rate = Some(rate);
            Ok(())
        }
        ("ab", _) if opt.spec.is_none() => {
            copies.bit_rate = true;
            expect(
                opt,
                is_digits(t) && t.parse::<u32>().is_ok_and(|b| (32_000..=640_000).contains(&b)),
            )
        }
        // AAC-LC is the encoder's default profile.
        ("profile", _) if track(opt) == Some(StreamType::Audio) => {
            copies.profile = true;
            expect(opt, t == "aac_low")
        }
        (
            "preset" | "crf" | "b" | "maxrate" | "bufsize" | "profile" | "level" | "x264opts" | "sc_threshold"
            | "force_key_frames" | "vf",
            _,
        ) => {
            let taken = crate::video_encode::X264Request::default()
                .take(opt, t)
                .map_err(|_| bad_value(opt))?;
            if !taken {
                return Err(unsupported(opt));
            }
            copies.x264_options = true;
            Ok(())
        }
        ("acodec", _) if opt.spec.is_none() => {
            match t {
                "copy" => copies.audio_copy_unspecified = true,
                "aac" | "ac3" | "eac3" => {
                    copies.audio_ac3 = true;
                    copies.audio_aac = t == "aac";
                }
                _ => return Err(bad_value(opt)),
            }
            Ok(())
        }
        ("vn", _) => {
            copies.no_video = true;
            Ok(())
        }
        // Jellyfin's `-strict -2` for an experimental audio codec in MP4 (Opus, DTS, TrueHD).
        ("strict", _) => expect(opt, t == "-2"),
        ("tag", _) => {
            if track(opt) != Some(StreamType::Video) {
                return Err(unsupported(opt));
            }
            expect(opt, t == "hvc1")
        }
        ("map", OptValue::Map(map)) => {
            let ok = match &map.source {
                MapSource::Stream {
                    file: 0,
                    spec: Some(StreamSpec::TypeIndex(StreamType::Video, 0)),
                } => !map.negative && !map.optional,
                // An absolute stream index (`-map 0:0 -map 0:1`): which stream it is, is checked when the input is opened.
                MapSource::Stream {
                    file: 0,
                    spec: Some(StreamSpec::Index(i)),
                } => !map.negative && !map.optional && *i < MAX_AUDIO_INDEX,
                // Stratos maps the audio track the user picked: `-map 0:a:<n>`.
                MapSource::Stream {
                    file: 0,
                    spec: Some(StreamSpec::TypeIndex(StreamType::Audio, n)),
                } => !map.negative && !map.optional && *n < MAX_AUDIO_INDEX,
                MapSource::Stream {
                    file: 0,
                    spec: Some(StreamSpec::Type(StreamType::Subtitle)),
                } => map.negative && !map.optional,
                _ => false,
            };
            if ok {
                Ok(())
            } else {
                Err(FallbackReason::UnsupportedValue {
                    option: "map".into(),
                    value: "map argument".into(),
                })
            }
        }
        ("map_metadata" | "map_chapters", _) => expect(opt, t == "-1"),
        ("threads", _) => expect(opt, is_digits(t)),
        ("copyts", _) => Ok(()),
        // No subtitle / data streams: a no-op once the maps are explicit (`decide` checks the plan).
        ("sn" | "dn", _) => Ok(()),
        ("avoid_negative_ts", _) => expect(opt, t == "disabled"),
        ("max_muxing_queue_size", _) | ("start_number", _) | ("max_delay", _) => expect(opt, is_digits(t)),
        ("f", _) => expect(opt, t == "hls"),
        ("hls_time", _) => expect(
            opt,
            is_seconds(t) && t.bytes().any(|b| b != b'0' && b != b'.' && b != b':'),
        ),
        ("hls_segment_type", _) => expect(opt, matches!(t, "fmp4" | "mpegts")),
        // Jellyfin's TS line (TS-05): the Annex B filter it names for a copied H.264/HEVC stream, and `-start_at_zero`,
        // which it adds to every video copy; both only with `-hls_segment_type mpegts` (`decide_remux` checks).
        ("bsf", _) if track(opt) == Some(StreamType::Video) => {
            expect(opt, matches!(t, "h264_mp4toannexb" | "hevc_mp4toannexb"))
        }
        ("bsf", _) if track(opt) == Some(StreamType::Audio) => expect(opt, t == "aac_adtstoasc"),
        ("start_at_zero", _) => Ok(()),
        // Jellyfin's TS event line adds `-flags -global_header`: an encoder flag, which changes no byte of a copy (TS-05,
        // measured on H.264 and HEVC).
        ("flags", _) if opt.spec.is_none() => expect(opt, t == "-global_header"),
        ("hls_playlist_type", _) => expect(opt, matches!(t, "vod" | "event")),
        // The shift the muxer adds to every timestamp (Stratos's `-output_ts_offset`), in seconds, may be negative.
        ("output_ts_offset", _) => expect(opt, crate::remux_mode::signed_micros(t).is_some()),
        ("hls_list_size", _) => expect(opt, t == "0"),
        ("hls_segment_options", _) => expect(opt, t == SEGMENT_OPTIONS),
        ("hls_fmp4_init_filename" | "hls_segment_filename" | "hls_base_url", _) => expect(opt, !t.is_empty()),
        _ => Err(unsupported(opt)),
    }
}

/// The output options of a progressive MP4 copy: Jellyfin's (`GetProgressiveVideoFullCommandLine`, read only).
fn progressive_output_option(opt: &Opt, copies: &mut Copies) -> Check {
    let t = text(opt);
    match opt.name.as_str() {
        "c"
        | "codec"
        | "map"
        | "map_metadata"
        | "map_chapters"
        | "threads"
        | "copyts"
        | "sn"
        | "dn"
        | "avoid_negative_ts"
        | "max_muxing_queue_size" => remux_output_option(opt, copies),
        "bsf" if track(opt) == Some(StreamType::Audio) => remux_output_option(opt, copies),
        "start_at_zero" => Ok(()),
        "f" => expect(opt, t == "mp4"),
        "movflags" => expect(opt, t.strip_prefix('+').unwrap_or(t) == PROGRESSIVE_MOVFLAGS),
        _ => Err(unsupported(opt)),
    }
}

fn decide_remux(command: &CommandLine) -> Route {
    // `Ok(true)`: a progressive MP4, `Ok(false)`: HLS.
    let check = || -> Result<bool, FallbackReason> {
        for opt in &command.global {
            if opt.spec.is_some() {
                return Err(unsupported(opt));
            }
            match opt.name.as_str() {
                "stdin" | "nostdin" | "y" | "n" | "hide_banner" | "nostats" => {}
                "v" | "loglevel" => expect(opt, LOG_LEVELS.contains(&text(opt)))?,
                "progress" => expect(opt, progress_target(text(opt)).is_some())?,
                "stats_period" => expect(opt, crate::remux_mode::stats_period(text(opt)).is_some())?,
                _ => return Err(unsupported(opt)),
            }
        }
        let ([input], [output]) = (command.inputs.as_slice(), command.outputs.as_slice()) else {
            return Err(FallbackReason::WrongFileCount);
        };
        once(&input.options, "protocol_whitelist")?;
        let protocols = whitelist(&input.options);
        let concat = crate::concat_input::options(&input.options)
            .map_err(|_| FallbackReason::UnsupportedOption("f/safe".to_owned()))?;
        if concat.is_some() {
            crate::concat_input::script_location(&input.url, protocols)
                .ok_or_else(|| FallbackReason::UnsupportedInput(input.url.clone()))?;
        } else {
            input_supported(&input.url, REMUX_EXTENSIONS, protocols)?;
        }
        for opt in &input.options {
            if opt.spec.is_some() {
                return Err(unsupported(opt));
            }
            match opt.name.as_str() {
                "ss" => expect(opt, is_seconds(text(opt)))?,
                "f" | "safe" if concat.is_some() => (),
                "protocol_whitelist" => expect(opt, is_whitelist(text(opt)))?,
                // How deeply FFmpeg probes the input: for a file with an index (MP4, Matroska) the streams are the same.
                "analyzeduration" | "probesize" => expect(opt, is_size(text(opt)))?,
                // `+genpts` makes up missing presentation times, which a file with an index does not have.
                "fflags" => expect(opt, matches!(text(opt), "+genpts" | "genpts"))?,
                _ => return Err(unsupported(opt)),
            }
        }
        let progressive = extension(&output.url).as_deref() == Some("mp4") && output_path(&output.url).is_some();
        if progressive {
            if concat.is_some() {
                return Err(FallbackReason::UnsupportedOutput(output.url.clone()));
            }
            if let Some(opt) = command
                .global
                .iter()
                .find(|opt| matches!(opt.name.as_str(), "stdin" | "stats_period"))
            {
                return Err(unsupported(opt));
            }
            let mut copies = Copies::default();
            for opt in &output.options {
                progressive_output_option(opt, &mut copies)?;
            }
            let has = |name: &str| output.options.iter().any(|o| o.name == name);
            if !has("f") {
                return Err(FallbackReason::Missing("-f mp4"));
            }
            if !has("movflags") {
                return Err(FallbackReason::Missing("-movflags frag_keyframe+empty_moov+delay_moov"));
            }
            // Without maps FFmpeg picks the streams itself (and may add a subtitle stream); not reproduced (R13).
            if !has("map") {
                return Err(FallbackReason::Missing("-map"));
            }
            if !(copies.video && copies.audio) || copies.audio_ac3 {
                return Err(FallbackReason::NotAllCopy);
            }
            return Ok(true);
        }
        if extension(&output.url).as_deref() != Some("m3u8") || output_path(&output.url).is_none() {
            return Err(FallbackReason::UnsupportedOutput(output.url.clone()));
        }
        let mut copies = Copies::default();
        for opt in &output.options {
            remux_output_option(opt, &mut copies)?;
        }
        let has = |name: &str| output.options.iter().any(|o| o.name == name);
        // Options of one segment type only: the TS line's filter and `-start_at_zero`, fMP4's init file and segment
        // options (the reference refuses those for TS segments).
        let mpegts = output
            .options
            .iter()
            .any(|o| o.name == "hls_segment_type" && text(o) == "mpegts");
        let foreign: &[&str] = if mpegts {
            &["hls_fmp4_init_filename", "hls_segment_options"]
        } else {
            &["bsf", "start_at_zero", "flags"]
        };
        if let Some(opt) = output.options.iter().find(|o| {
            if o.name == "bsf" {
                mpegts == (track(o) == Some(StreamType::Audio))
            } else {
                foreign.contains(&o.name.as_str())
            }
        }) {
            return Err(unsupported(opt));
        }
        for required in ["f", "hls_segment_type"] {
            if !has(required) {
                return Err(FallbackReason::Missing(match required {
                    "f" => "-f hls",
                    _ => "-hls_segment_type fmp4",
                }));
            }
        }
        // An audio transcode needs `-ac` and `-ab` and can request an encoder rate with `-ar`.
        if copies.audio_ac3 {
            let codec = if copies.audio_aac {
                OutputCodec::Aac
            } else {
                OutputCodec::Ac3
            };
            if let Some(rate) = copies.sample_rate
                && !codec.rates().contains(&rate)
            {
                return Err(FallbackReason::UnsupportedValue {
                    option: "ar".into(),
                    value: rate.to_string(),
                });
            }
            if copies.audio || copies.audio_copy_unspecified || !copies.channels || !copies.bit_rate {
                return Err(FallbackReason::NotAllCopy);
            }
        } else if copies.channels || copies.bit_rate || copies.sample_rate.is_some() || copies.volume {
            return Err(FallbackReason::NotAllCopy);
        }
        if copies.profile && !copies.audio_aac {
            return Err(FallbackReason::NotAllCopy);
        }
        // libx264's options and `-vf` belong to the video transcode alone.
        if copies.x264_options && !copies.video_x264 || copies.video_x264 && copies.video {
            return Err(FallbackReason::NotAllCopy);
        }
        let video_and_audio = (copies.video || copies.video_x264) && (copies.audio || copies.audio_ac3);
        let audio_only = copies.no_video
            && (copies.audio_copy_unspecified || copies.audio_ac3)
            && !(copies.video || copies.video_x264);
        if !(video_and_audio || audio_only) {
            return Err(FallbackReason::NotAllCopy);
        }
        Ok(false)
    };
    match check() {
        Ok(true) => Route::Handled(Family::ProgressiveMp4),
        Ok(false) => Route::Handled(Family::DirectStreamHls),
        Err(reason) => Route::Fallback(reason),
    }
}

/// Input extensions of the subtitle conversion; `sme_media::subtitles::to_srt::convert` decides per file.
const SUBTITLE_EXTENSIONS: &[&str] = &[
    "srt", "vtt", "smi", "sami", "lrc", "aqt", "pjs", "sub", "txt", "stl", "jss",
];

/// A command with a `-c:s` output option is the subtitle conversion (or goes to the fallback as such).
fn is_subtitle_command(command: &CommandLine) -> bool {
    command.outputs.iter().flat_map(|o| &o.options).any(|o| {
        matches!(o.name.as_str(), "c" | "codec" | "scodec")
            && matches!(o.spec, Some(StreamSpec::Type(StreamType::Subtitle)))
    })
}

/// Resolve an absent or supported `-sub_charenc` option. Repeated and unsupported settings delegate.
pub fn subtitle_charset(options: &[Opt]) -> Option<Charset> {
    let mut found = options.iter().filter(|o| o.name == "sub_charenc");
    let Some(first) = found.next() else {
        return Some(Charset::Automatic);
    };
    if found.next().is_some() {
        return None;
    }
    Charset::from_option(text(first))
}

fn decide_subtitle(command: &CommandLine) -> Route {
    let check = || -> Check {
        for opt in &command.global {
            if opt.spec.is_some() {
                return Err(unsupported(opt));
            }
            match opt.name.as_str() {
                "y" | "n" | "hide_banner" | "nostdin" | "nostats" => {}
                "v" | "loglevel" => expect(opt, LOG_LEVELS.contains(&text(opt)))?,
                _ => return Err(unsupported(opt)),
            }
        }
        // Without `-y` FFmpeg asks before it overwrites a file: the engine does not reproduce that.
        if overwrite_mode(command).is_none() {
            return Err(FallbackReason::Missing("-y"));
        }
        let ([input], [output]) = (command.inputs.as_slice(), command.outputs.as_slice()) else {
            return Err(FallbackReason::WrongFileCount);
        };
        for opt in &input.options {
            if opt.name != "sub_charenc" || opt.spec.is_some() {
                return Err(unsupported(opt));
            }
        }
        if subtitle_charset(&input.options).is_none() {
            let opt = input
                .options
                .iter()
                .find(|o| o.name == "sub_charenc")
                .ok_or(FallbackReason::Missing("-sub_charenc"))?;
            return Err(bad_value(opt));
        }
        match locate(&input.url, None) {
            Some(Location::File(path))
                if extension(&path).is_some_and(|e| SUBTITLE_EXTENSIONS.contains(&e.as_str())) => {}
            _ => return Err(FallbackReason::UnsupportedInput(input.url.clone())),
        }
        if extension(&output.url).as_deref() != Some("srt") || output_path(&output.url).is_none() {
            return Err(FallbackReason::UnsupportedOutput(output.url.clone()));
        }
        let [codec] = output.options.as_slice() else {
            return Err(FallbackReason::NotAllCopy);
        };
        if !matches!(codec.name.as_str(), "c" | "codec")
            || !matches!(codec.spec, Some(StreamSpec::Type(StreamType::Subtitle)))
        {
            return Err(unsupported(codec));
        }
        expect(codec, text(codec) == "srt")
    };
    match check() {
        Ok(()) => Route::Handled(Family::SubtitleToSrt),
        Err(reason) => Route::Fallback(reason),
    }
}

/// Input extensions of the track extraction.
const EXTRACT_INPUTS: &[&str] = &["mkv", "mka", "webm", "mp4", "m4v", "mov"];
/// The Matroska ones: their tracks are copied (`-c:s copy`); the MP4 ones hold `mov_text`, converted (`-c:s srt`).
const EXTRACT_MATROSKA: &[&str] = &["mkv", "mka", "webm"];

/// The input of the two subtitle lines that read a container: one valid `-protocol_whitelist` at most (Stratos reads
/// its share-based library through loopback HTTP, mail 2026-11-01 13:00), and a local Matroska or MP4 file or a loopback
/// HTTP resource the whitelist allows. `Some(true)` for a Matroska file, `Some(false)` for MP4, `None` for HTTP, whose
/// container is read from its first bytes when the file is opened.
fn subtitle_input(input: &Input) -> Result<Option<bool>, FallbackReason> {
    for opt in &input.options {
        if opt.spec.is_some() || opt.name != "protocol_whitelist" {
            return Err(unsupported(opt));
        }
        expect(opt, is_whitelist(text(opt)))?;
    }
    once(&input.options, "protocol_whitelist")?;
    match locate(&input.url, whitelist(&input.options)) {
        Some(Location::Http(_)) => Ok(None),
        Some(Location::File(path)) => match extension(&path) {
            Some(e) if EXTRACT_INPUTS.contains(&e.as_str()) => Ok(Some(EXTRACT_MATROSKA.contains(&e.as_str()))),
            _ => Err(FallbackReason::UnsupportedInput(input.url.clone())),
        },
        None => Err(FallbackReason::UnsupportedInput(input.url.clone())),
    }
}
/// Most outputs one extraction command may have (a file has a handful of subtitle tracks; the limit bounds the work).
const MAX_EXTRACT_OUTPUTS: usize = 64;

/// Jellyfin's extraction line (`SubtitleEncoder.ExtractAllExtractableSubtitlesInternal`): one Matroska input (or MP4 with
/// `-c:s srt`; a local file or loopback HTTP, [`subtitle_input`]) and, per subtitle track,
/// `-map 0:N -an -vn -c:s copy -flush_packets 1 <out>.<srt|ass|sup>`. Which tracks the engine can copy
/// exactly is decided when the file is opened.
fn decide_extract(command: &CommandLine) -> Route {
    let check = || -> Check {
        for opt in &command.global {
            if opt.spec.is_some() {
                return Err(unsupported(opt));
            }
            match opt.name.as_str() {
                "y" | "n" | "hide_banner" | "nostdin" | "nostats" => {}
                "v" | "loglevel" => expect(opt, LOG_LEVELS.contains(&text(opt)))?,
                _ => return Err(unsupported(opt)),
            }
        }
        if overwrite_mode(command).is_none() {
            return Err(FallbackReason::Missing("-y"));
        }
        let [input] = command.inputs.as_slice() else {
            return Err(FallbackReason::WrongFileCount);
        };
        // Over HTTP the codec says which container the command expects (`copy` from Matroska, `srt` from MP4); the
        // engine checks the bytes against it when it opens the input.
        let mut matroska = subtitle_input(input)?;
        if command.outputs.is_empty() || command.outputs.len() > MAX_EXTRACT_OUTPUTS {
            return Err(FallbackReason::WrongFileCount);
        }
        for output in &command.outputs {
            let ext = extension(&output.url);
            if !matches!(ext.as_deref(), Some("srt" | "ass" | "sup")) || output_path(&output.url).is_none() {
                return Err(FallbackReason::UnsupportedOutput(output.url.clone()));
            }
            let (mut map, mut an, mut vn, mut codec, mut flush, mut format) =
                (false, false, false, false, false, false);
            for opt in &output.options {
                let seen = match opt.name.as_str() {
                    "map" => {
                        let ok = matches!(
                            &opt.value,
                            OptValue::Map(m) if !m.negative && !m.optional
                                && matches!(m.source, MapSource::Stream { file: 0, spec: Some(StreamSpec::Index(i)) } if i < MAX_AUDIO_INDEX)
                        );
                        if !ok {
                            return Err(bad_value(opt));
                        }
                        &mut map
                    }
                    "an" => &mut an,
                    "vn" => &mut vn,
                    "c" | "codec" => {
                        if !matches!(opt.spec, Some(StreamSpec::Type(StreamType::Subtitle))) {
                            return Err(unsupported(opt));
                        }
                        let copy = match (matroska, text(opt)) {
                            (Some(m), t) => {
                                expect(opt, t == if m { "copy" } else { "srt" })?;
                                m
                            }
                            (None, "copy") => true,
                            (None, "srt") => false,
                            (None, _) => return Err(bad_value(opt)),
                        };
                        matroska = Some(copy);
                        &mut codec
                    }
                    "f" if opt.spec.is_none() && ext.as_deref() == Some("sup") => {
                        expect(opt, text(opt) == "sup")?;
                        &mut format
                    }
                    "flush_packets" => {
                        expect(opt, text(opt) == "1")?;
                        &mut flush
                    }
                    _ => return Err(unsupported(opt)),
                };
                if std::mem::replace(seen, true) {
                    return Err(unsupported(opt));
                }
            }
            if !(map && an && vn && codec) {
                return Err(FallbackReason::NotAllCopy);
            }
        }
        Ok(())
    };
    match check() {
        Ok(()) => Route::Handled(Family::SubtitleExtract),
        Err(reason) => Route::Fallback(reason),
    }
}

/// The codec name and the muxer name Stratos's re-encoding line pairs (`-c:s` and `-f`).
const ENCODE_PAIRS: &[(&str, &str)] = &[("webvtt", "webvtt"), ("subrip", "srt"), ("ass", "ass")];

/// The outputs one re-encoding run may write: Stratos extracts every text track in one pass (mail 2026-11-02, 14:45:
/// real films with 23 to 27 outputs). The bytes held until the files are written have their own limit
/// (`subtitle_mode::run_encode`), so this only bounds the work per run.
pub const MAX_ENCODE_OUTPUTS: usize = 64;

/// Stratos's embedded subtitle line: one Matroska or MP4 input (a local file or loopback HTTP, [`subtitle_input`]) and
/// one to [`MAX_ENCODE_OUTPUTS`] outputs, each `-map 0:N -c:s <codec> -f <muxer>` with the codec and the muxer of one pair
/// of [`ENCODE_PAIRS`]. Output names are free (Stratos writes `.part`).
/// Whether the engine can write every track exactly is decided when the file is opened.
fn decide_encode(command: &CommandLine) -> Route {
    let check = || -> Check {
        for opt in &command.global {
            if opt.spec.is_some() {
                return Err(unsupported(opt));
            }
            match opt.name.as_str() {
                "y" | "n" | "hide_banner" | "nostdin" | "nostats" => {}
                "v" | "loglevel" => expect(opt, LOG_LEVELS.contains(&text(opt)))?,
                _ => return Err(unsupported(opt)),
            }
        }
        if overwrite_mode(command).is_none() {
            return Err(FallbackReason::Missing("-y"));
        }
        let [input] = command.inputs.as_slice() else {
            return Err(FallbackReason::WrongFileCount);
        };
        subtitle_input(input)?;
        if command.outputs.is_empty() || command.outputs.len() > MAX_ENCODE_OUTPUTS {
            return Err(FallbackReason::WrongFileCount);
        }
        command.outputs.iter().try_for_each(encode_output)
    };
    match check() {
        Ok(()) => Route::Handled(Family::SubtitleEncode),
        Err(reason) => Route::Fallback(reason),
    }
}

/// One output of the re-encoding line: `-map 0:N -c:s <codec> -f <muxer>` and a file name.
fn encode_output(output: &Output) -> Check {
    if output_path(&output.url).is_none() {
        return Err(FallbackReason::UnsupportedOutput(output.url.clone()));
    }
    let (mut map, mut codec, mut format) = (false, None, None);
    for opt in &output.options {
        match opt.name.as_str() {
            "map" => {
                let ok = matches!(
                    &opt.value,
                    OptValue::Map(m) if !m.negative && !m.optional
                        && matches!(m.source, MapSource::Stream { file: 0, spec: Some(StreamSpec::Index(i)) } if i < MAX_AUDIO_INDEX)
                );
                if !ok || std::mem::replace(&mut map, true) {
                    return Err(bad_value(opt));
                }
            }
            "c" | "codec" => {
                if !matches!(opt.spec, Some(StreamSpec::Type(StreamType::Subtitle))) || codec.is_some() {
                    return Err(unsupported(opt));
                }
                codec = Some(text(opt));
            }
            "f" => {
                if opt.spec.is_some() || format.is_some() {
                    return Err(unsupported(opt));
                }
                format = Some(text(opt));
            }
            _ => return Err(unsupported(opt)),
        }
    }
    let (Some(codec), Some(format)) = (codec, format) else {
        return Err(FallbackReason::Missing("-c:s and -f"));
    };
    if !map {
        return Err(FallbackReason::Missing("-map"));
    }
    if !ENCODE_PAIRS.contains(&(codec, format)) {
        return Err(FallbackReason::UnsupportedValue {
            option: "c:s".to_owned(),
            value: format!("{codec} with -f {format}"),
        });
    }
    Ok(())
}

/// What the command says about a file that is already there: `Some(false)` for exactly one `-y` (overwrite), `Some(true)`
/// for exactly one `-n` (never overwrite), `None` for neither (FFmpeg asks) or both (the last one wins in FFmpeg, which is
/// not reproduced)..
pub fn overwrite_mode(command: &CommandLine) -> Option<bool> {
    let count = |name: &str| command.global.iter().filter(|o| o.name == name).count();
    match (count("y"), count("n")) {
        (1, 0) => Some(false),
        (0, 1) => Some(true),
        _ => None,
    }
}

/// With `-n` and an output that is already there FFmpeg stops with "File '...' already exists. Exiting." after it has
/// opened the outputs before it (measured: an earlier new output is left behind empty), which the families that write
/// plain files leave to the reference instead of reproducing. The HLS muxer opens its files itself and
/// overwrites like `-y` (measured on the playlist, the init segment and a segment), so that family does not ask.
pub fn output_blocked(command: &CommandLine) -> bool {
    overwrite_mode(command) == Some(true)
        && command
            .outputs
            .iter()
            .any(|o| output_path(&o.url).is_none_or(|path| std::fs::symlink_metadata(path).is_ok()))
}

/// Matroska extensions accepted by `-dump_attachment` (including `.mks` subtitle/font Matroska files).
const ATTACHMENT_INPUTS: &[&str] = &["mkv", "mka", "webm", "mks"];

/// True when the command carries a `-dump_attachment` option on an input or in trailing options.
fn is_attachment_command(command: &CommandLine) -> bool {
    command
        .inputs
        .iter()
        .any(|input| input.options.iter().any(|opt| opt.name == "dump_attachment"))
        || command.trailing.iter().any(|opt| opt.name == "dump_attachment")
}

/// Jellyfin's explicit attachment extraction lines (SUB-05, `MENG-R1-R1.3.md` §12): one Matroska input (local file or
/// loopback HTTP), one or more `-dump_attachment:IDX <path>` input options with explicit numeric stream indices and
/// non-empty local paths, and optionally `-t 0 -f null null`. The `-dump_attachment:t ""` form takes file names from
/// the media file and stays with the fallback (security.md).
fn decide_attachment_dump(command: &CommandLine) -> Route {
    let check = || -> Check {
        if let Some(opt) = command.trailing.first() {
            return Err(unsupported(opt));
        }
        let (mut y_count, mut n_count) = (0usize, 0usize);
        for opt in &command.global {
            if opt.spec.is_some() {
                return Err(unsupported(opt));
            }
            match opt.name.as_str() {
                "y" => y_count += 1,
                "n" => n_count += 1,
                "hide_banner" | "nostdin" | "nostats" => {}
                "v" | "loglevel" => expect(opt, LOG_LEVELS.contains(&text(opt)))?,
                _ => return Err(unsupported(opt)),
            }
        }
        if y_count + n_count > 1 {
            return Err(FallbackReason::UnsupportedOption("-y/-n".to_owned()));
        }
        let [input] = command.inputs.as_slice() else {
            return Err(FallbackReason::WrongFileCount);
        };
        let mut dump_count = 0usize;
        for opt in &input.options {
            match opt.name.as_str() {
                "dump_attachment" => {
                    if !matches!(opt.spec, Some(StreamSpec::Index(_))) {
                        return Err(unsupported(opt));
                    }
                    let path = text(opt);
                    if path.is_empty() || output_path(path).is_none() {
                        return Err(bad_value(opt));
                    }
                    dump_count += 1;
                    if dump_count > sme_media::matroska::attachments::MAX_ATTACHMENTS {
                        return Err(bad_value(opt));
                    }
                }
                "protocol_whitelist" => {
                    if opt.spec.is_some() {
                        return Err(unsupported(opt));
                    }
                    expect(opt, is_whitelist(text(opt)))?;
                }
                _ => return Err(unsupported(opt)),
            }
        }
        once(&input.options, "protocol_whitelist")?;
        if dump_count == 0 {
            return Err(FallbackReason::Missing("-dump_attachment"));
        }
        match locate(&input.url, whitelist(&input.options)) {
            Some(Location::Http(_)) => {}
            Some(Location::File(path)) if extension(&path).is_some_and(|e| ATTACHMENT_INPUTS.contains(&e.as_str())) => {
            }
            _ => return Err(FallbackReason::UnsupportedInput(input.url.clone())),
        }
        match command.outputs.as_slice() {
            [] => Ok(()),
            [output] => {
                if output.url != "null" {
                    return Err(FallbackReason::UnsupportedOutput(output.url.clone()));
                }
                let (mut seen_t, mut seen_f) = (false, false);
                for opt in &output.options {
                    if opt.spec.is_some() {
                        return Err(unsupported(opt));
                    }
                    let slot = match opt.name.as_str() {
                        "t" => {
                            expect(opt, text(opt) == "0")?;
                            &mut seen_t
                        }
                        "f" => {
                            expect(opt, text(opt) == "null")?;
                            &mut seen_f
                        }
                        _ => return Err(unsupported(opt)),
                    };
                    if std::mem::replace(slot, true) {
                        return Err(unsupported(opt));
                    }
                }
                if !(seen_t && seen_f) {
                    return Err(FallbackReason::Missing("-t 0 -f null"));
                }
                Ok(())
            }
            _ => Err(FallbackReason::WrongFileCount),
        }
    };
    match check() {
        Ok(()) => Route::Handled(Family::AttachmentDump),
        Err(reason) => Route::Fallback(reason),
    }
}

/// Decides the route of a parsed command.
pub fn decide(command: &CommandLine) -> Route {
    match command.program {
        Program::Ffprobe => decide_probe(command),
        Program::Ffmpeg if is_attachment_command(command) => decide_attachment_dump(command),
        Program::Ffmpeg
            if is_subtitle_command(command)
                && command
                    .outputs
                    .iter()
                    .any(|o| o.options.iter().any(|x| x.name == "map")) =>
        {
            if command.outputs.iter().any(|out| {
                out.options
                    .iter()
                    .any(|option| option.name == "f" && text(option) != "sup")
            }) {
                decide_encode(command)
            } else {
                decide_extract(command)
            }
        }
        Program::Ffmpeg if is_subtitle_command(command) => decide_subtitle(command),
        Program::Ffmpeg
            if command
                .outputs
                .iter()
                .any(|out| out.options.iter().any(|opt| opt.name == "f" && text(opt) == "wav")) =>
        {
            match crate::wav_mode::plan(command) {
                Ok(_) => Route::Handled(Family::WavCut),
                Err(reason) => Route::Fallback(reason),
            }
        }
        Program::Ffmpeg => decide_remux(command),
    }
}

/// Parses a full argument list (program name first) and decides; a command that does not parse is a fallback.
pub fn route_args(args: &[String]) -> Route {
    match parse_with_program(args) {
        Ok(command) => decide(&command),
        Err(err) => Route::Fallback(FallbackReason::Parse(err)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::has_protocol;

    fn route(text: &str) -> Route {
        let args: Vec<String> = text.split_whitespace().map(str::to_owned).collect();
        route_args(&args)
    }

    const REMUX: &str = "ffmpeg -nostdin -i in.mkv -map_metadata -1 -map_chapters -1 -threads 1 -map 0:v:0 -map 0:a:0 \
        -codec:v:0 copy -codec:a:0 copy -copyts -avoid_negative_ts disabled -max_muxing_queue_size 2048 -f hls \
        -max_delay 5000000 -hls_time 6 -hls_segment_type fmp4 -hls_fmp4_init_filename init.mp4 -start_number 0 \
        -hls_segment_filename seg%d.mp4 -hls_playlist_type vod -hls_list_size 0 \
        -hls_segment_options movflags=+frag_discont+skip_sidx -y out/index.m3u8";

    /// Jellyfin's software video line (VID-02b) in place of the video copy.
    const X264_VIDEO: &str = "-codec:v:0 libx264 -preset veryfast -crf 23 -maxrate 2000000 -bufsize 4000000 \
        -profile:v:0 high -level 41 -x264opts:0 subme=0:me_range=16:rc_lookahead=10:me=hex:open_gop=0 \
        -force_key_frames:0 expr:gte(t,n_forced*3) -sc_threshold:v:0 0 \
        -vf setparams=color_primaries=bt709:color_trc=bt709:colorspace=bt709,scale=trunc(min(max(iw\\,ih*a)\\,1280)/2)*2:trunc(ow/a/2)*2,format=yuv420p";

    #[test]
    fn route_libx264_line_is_served_only_in_the_gpl_build() {
        let line = REMUX.replace("-codec:v:0 copy", X264_VIDEO);
        let expected = if crate::video_encode::LIBX264 {
            Route::Handled(Family::DirectStreamHls)
        } else {
            Route::Fallback(FallbackReason::UnsupportedValue {
                option: "codec".into(),
                value: "libx264".into(),
            })
        };
        assert_eq!(route(&line), expected);
    }

    /// VID-03: Stratos's transcode line (`HlsCommandFactory.Build`: quoted `-vf`, `-b:v` with `-maxrate:v`/`-bufsize:v`,
    /// no `-copyts`, `-output_ts_offset`) reaches the engine in the GPL build.
    #[test]
    fn route_stratos_libx264_line_is_served_only_in_the_gpl_build() {
        let line = r"ffmpeg -hide_banner -nostdin -v error -y -ss 30 -protocol_whitelist http,tcp -i http://127.0.0.1:8096/media/x -map 0:0 -map 0:1 -map_metadata -1 -map_chapters -1 -sn -vf scale=w=\'min(iw\,1920)\':h=\'min(ih\,1080)\':force_original_aspect_ratio=\'decrease\':force_divisible_by=\'2\',format=pix_fmts=\'yuv420p\' -c:v libx264 -preset veryfast -profile:v high -force_key_frames expr:gte(t,n_forced*6) -sc_threshold:v 0 -b:v 7616000 -maxrate:v 7616000 -bufsize:v 15232000 -c:a copy -output_ts_offset 30 -max_muxing_queue_size 2048 -f hls -hls_time 6 -hls_playlist_type event -hls_list_size 0 -hls_segment_type fmp4 -hls_fmp4_init_filename init.mp4 -hls_segment_filename file:/w/segment-%d.m4s -start_number 5 file:/w/ffmpeg.m3u8";
        let routed = route(line);
        if crate::video_encode::LIBX264 {
            assert_eq!(routed, Route::Handled(Family::DirectStreamHls));
        } else {
            assert!(matches!(routed, Route::Fallback(_)), "{routed:?}");
        }
        assert!(matches!(
            route(&line.replace("-b:v 7616000", "-b:v 1x")),
            Route::Fallback(_)
        ));
    }

    #[test]
    fn route_libx264_options_need_the_libx264_transcode_and_served_values() {
        // The encoder's options next to a video copy.
        assert_eq!(
            route(&REMUX.replace("-codec:v:0 copy", "-codec:v:0 copy -preset veryfast")),
            Route::Fallback(FallbackReason::NotAllCopy)
        );
        if !crate::video_encode::LIBX264 {
            return;
        }
        for (from, to) in [
            ("format=yuv420p", "yadif,format=yuv420p"),
            ("-preset veryfast", "-preset turbo"),
            ("-profile:v:0 high", "-profile:v:0 high10"),
            ("expr:gte(t,n_forced*3)", "expr:gte(t,n_forced*3)+1"),
            ("-crf 23", "-crf 60"),
        ] {
            let line = REMUX.replace("-codec:v:0 copy", &X264_VIDEO.replace(from, to));
            assert!(matches!(route(&line), Route::Fallback(_)), "{to}");
        }
    }

    #[test]
    fn route_remux_admits_the_global_and_input_options_that_change_no_output_file() {
        // what Jellyfin puts in front of the direct-stream command besides `-nostdin`.
        for (from, to) in [
            ("ffmpeg -nostdin", "ffmpeg -hide_banner -nostdin"),
            ("ffmpeg -nostdin", "ffmpeg -nostats -nostdin"),
            ("ffmpeg -nostdin", "ffmpeg -loglevel error -nostdin"),
            ("ffmpeg -nostdin", "ffmpeg -v warning -nostdin"),
            ("-i in.mkv", "-analyzeduration 200M -i in.mkv"),
            ("-i in.mkv", "-probesize 1G -i in.mkv"),
            ("-i in.mkv", "-analyzeduration 5000000 -probesize 1000000 -i in.mkv"),
            ("-i in.mkv", "-fflags +genpts -i in.mkv"),
            ("-i in.mkv", "-ss 12.5 -i in.mkv"),
            ("ffmpeg -nostdin", "ffmpeg -progress pipe:1 -nostdin"),
            ("ffmpeg -nostdin", "ffmpeg -progress file:/tmp/p.txt -nostdin"),
        ] {
            let line = REMUX.replace(from, to);
            assert_eq!(route(&line), Route::Handled(Family::DirectStreamHls), "{to}");
        }
    }

    #[test]
    fn route_remux_still_refuses_options_that_change_the_output_or_the_exit_code() {
        for (from, to) in [
            ("ffmpeg -nostdin", "ffmpeg -loglevel debug -nostdin"),
            ("ffmpeg -nostdin", "ffmpeg -progress http://127.0.0.1:1/p -nostdin"),
            ("ffmpeg -nostdin", "ffmpeg -stats -nostdin"),
            ("-i in.mkv", "-fflags +genpts+igndts -i in.mkv"),
            ("-i in.mkv", "-fflags +discardcorrupt -i in.mkv"),
            ("-i in.mkv", "-analyzeduration -1 -i in.mkv"),
            ("-i in.mkv", "-probesize 12x -i in.mkv"),
            ("-i in.mkv", "-re -i in.mkv"),
        ] {
            let line = REMUX.replace(from, to);
            assert!(matches!(route(&line), Route::Fallback(_)), "{to}");
        }
    }

    const Y4M: &str = "ffmpeg -nostdin -y -i in.y4m -vf scale=640:360 -pix_fmt yuv420p -f yuv4mpegpipe out.y4m";

    /// VID-01b: the y4m resize is not served (the C-path scaler is kept in `sme-media`, pending a speed decision), so
    /// every `-vf scale` command on a `.y4m` goes to the fallback.
    #[test]
    fn route_y4m_scale_is_left_to_the_fallback() {
        for line in [
            Y4M,
            "ffmpeg -y -i a.Y4M -vf scale=1:16384 b.y4m",
            "ffmpeg -n -v error -i a.y4m -vf scale=3:5 -f yuv4mpegpipe b.raw",
        ] {
            assert!(matches!(route(line), Route::Fallback(_)), "{line}");
        }
    }

    #[test]
    fn route_probe_json_of_mkv_and_avi_is_handled() {
        let r = route("ffprobe -v warning -threads 0 -print_format json -show_streams -show_format -i /m/a.MKV");
        assert_eq!(r, Route::Handled(Family::Probe));
        let avi = route("ffprobe -print_format json -show_format -i a.avi");
        assert_eq!(avi, Route::Handled(Family::Probe));
    }

    #[test]
    fn route_probe_without_json_or_with_other_inputs_options_is_fallback() {
        assert!(matches!(
            route("ffprobe -show_format -i a.mkv"),
            Route::Fallback(FallbackReason::Missing(_))
        ));
        assert!(matches!(
            route("ffprobe -print_format json -i a.mkv"),
            Route::Fallback(FallbackReason::Missing(_))
        ));
        assert!(matches!(
            route("ffprobe -print_format json -show_format -i a.bin"),
            Route::Fallback(FallbackReason::UnsupportedInput(_))
        ));
        assert!(matches!(
            route("ffprobe -print_format json -show_packets -i a.mkv"),
            Route::Fallback(FallbackReason::Parse(_) | FallbackReason::UnsupportedOption(_))
        ));
        assert!(matches!(
            route("ffprobe -print_format json -show_format -i -"),
            Route::Fallback(FallbackReason::UnsupportedInput(_))
        ));
        assert!(matches!(
            route("ffprobe -v debug -print_format json -show_format -i a.mkv"),
            Route::Fallback(FallbackReason::UnsupportedValue { .. })
        ));
    }

    /// Stratos's command (`HlsCommandFactory`).
    const STRATOS: &str = "ffmpeg -hide_banner -nostdin -v error -y -progress pipe:1 -nostats -ss 12.5 \
        -protocol_whitelist http,tcp -i http://127.0.0.1:5000/media/abc -map 0:v:0 -map 0:a:1 -c:v copy -c:a copy \
        -map_metadata -1 -map_chapters -1 -copyts -output_ts_offset 12.5 -max_muxing_queue_size 2048 -f hls \
        -hls_time 6 -hls_playlist_type event -hls_list_size 0 -hls_segment_type fmp4 \
        -hls_fmp4_init_filename init.mp4 -hls_segment_filename file:/t/%d.m4s -start_number 2 file:/t/main.m3u8";

    #[test]
    fn route_stratos_direct_stream_line_is_handled() {
        assert_eq!(route(STRATOS), Route::Handled(Family::DirectStreamHls));
        for (from, to) in [
            ("-output_ts_offset 12.5", "-output_ts_offset -1"),
            ("-map 0:a:1", "-map 0:a:0"),
            ("-c:a copy", "-c:a copy -tag:v hvc1"),
        ] {
            assert_eq!(
                route(&STRATOS.replace(from, to)),
                Route::Handled(Family::DirectStreamHls),
                "{to}"
            );
        }
        for (from, to) in [
            ("-output_ts_offset 12.5", "-output_ts_offset 1e3"),
            ("-map 0:a:1", "-map 0:a:1000"),
            ("-c:a copy", "-c:a aac"),
            ("-hls_playlist_type event", "-hls_playlist_type live"),
        ] {
            assert!(matches!(route(&STRATOS.replace(from, to)), Route::Fallback(_)), "{to}");
        }
    }

    #[test]
    fn route_the_base_remux_line_is_handled() {
        assert_eq!(route(REMUX), Route::Handled(Family::DirectStreamHls));
    }

    /// Jellyfin's TS copy line (TS-05, `DynamicHlsController`).
    const TS: &str = "ffmpeg -ss 2 -i in.mkv -map_metadata -1 -map_chapters -1 -threads 0 -map 0:v:0 -map 0:a:0 \
        -map -0:s -codec:v:0 copy -tag:v:0 hvc1 -bsf:v hevc_mp4toannexb -start_at_zero -codec:a:0 copy -copyts \
        -avoid_negative_ts disabled -max_muxing_queue_size 2048 -f hls -max_delay 5000000 -hls_time 3 \
        -hls_segment_type mpegts -start_number 1 -hls_segment_filename seg%d.ts -hls_playlist_type event \
        -hls_list_size 0 -flags -global_header -hls_base_url hls/x/ -y out/index.m3u8";

    #[test]
    fn route_jellyfins_ts_line_is_handled_and_foreign_options_fall_back() {
        assert_eq!(route(TS), Route::Handled(Family::DirectStreamHls));
        for (from, to) in [
            ("-hls_list_size 0", "-hls_list_size 0 -hls_fmp4_init_filename init.mp4"),
            (
                "-hls_list_size 0",
                "-hls_list_size 0 -hls_segment_options movflags=+frag_discont",
            ),
            ("-bsf:v hevc_mp4toannexb", "-bsf:v hevc_metadata"),
            ("-bsf:v hevc_mp4toannexb", "-bsf:a aac_adtstoasc"),
            ("-flags -global_header", "-flags +global_header"),
        ] {
            assert!(matches!(route(&TS.replace(from, to)), Route::Fallback(_)), "{to}");
        }
        // The TS line's own options on the fMP4 line.
        for extra in ["-start_at_zero", "-flags -global_header", "-bsf:v h264_mp4toannexb"] {
            let line = REMUX.replace("-copyts", &format!("-copyts {extra}"));
            assert!(matches!(route(&line), Route::Fallback(_)), "{extra}");
        }
    }

    #[test]
    fn route_the_volume_boost_of_the_downmix_is_handled() {
        for gain in ["2", "1.5", "0.5", "10"] {
            let line = REMUX.replace(
                "-codec:a:0 copy",
                &format!("-codec:a:0 ac3 -ac 2 -ab 192000 -af volume={gain}"),
            );
            assert_eq!(route(&line), Route::Handled(Family::DirectStreamHls), "{line}");
        }
    }

    #[test]
    fn volume_gain_reads_plain_decimals_only() {
        assert_eq!(volume_gain("volume=2"), Some(2.0));
        assert_eq!(volume_gain("volume=1.5"), Some(1.5));
        assert_eq!(volume_gain("volume=0.25"), Some(0.25));
        for bad in [
            "volume=",
            "volume=0",
            "volume=-1",
            "volume=.5",
            "volume=2.",
            "volume=1e1",
            "volume=2dB",
            "volume=1+1",
            "volume=101",
            "volume=2:precision=double",
            "volume=0x2",
            "volume=1234567890",
            "volume= 2",
            "aresample=2",
            "volume=2,volume=2",
        ] {
            assert_eq!(volume_gain(bad), None, "{bad}");
        }
    }

    #[test]
    fn route_the_ac3_and_eac3_transcode_lines_with_both_ac_and_ab() {
        for codec in ["ac3", "eac3"] {
            for (channels, rate) in [("1", "96000"), ("2", "192000"), ("6", "640000")] {
                let line = REMUX.replace(
                    "-codec:a:0 copy",
                    &format!("-codec:a:0 {codec} -ac {channels} -ab {rate}"),
                );
                assert_eq!(route(&line), Route::Handled(Family::DirectStreamHls), "{line}");
            }
        }
    }

    #[test]
    fn route_the_ac3_transcode_line_refuses_every_other_shape() {
        let with = |audio: &str| REMUX.replace("-codec:a:0 copy", audio);
        for audio in [
            "-codec:a:0 ac3 -ac 6",                                         // no bit rate
            "-codec:a:0 ac3 -ab 640000",                                    // no channel count
            "-codec:a:0 ac3 -ac 3 -ab 640000",                              // a count HLS avoids
            "-codec:a:0 ac3 -ac 8 -ab 640000",                              // above AC-3's six
            "-codec:a:0 ac3 -ac 6 -ab 640001x",                             // not a number
            "-codec:a:0 ac3 -ac 6 -ab 31999",                               // below the encoder's range
            "-codec:a:0 ac3 -ac 6 -ab 640001",                              // above AC-3's 640 kb/s
            "-codec:a:0 ac3 -ac 6 -ab 640000 -ar 11025",                    // AC-3 does not take this rate
            "-codec:a:0 ac3 -ac 2 -ab 128000 -ar 44100 -ar 48000",          // two rates
            "-codec:a:0 ac3 -ac 2 -ab 128000 -ar:a:1 44100",                // another output track
            "-codec:a:0 copy -ar 44100",                                    // a copy is not resampled
            "-codec:a:0 ac3 -ac 6 -ab 640000 -af volume=2dB",               // a filter with a unit
            "-codec:a:0 ac3 -ac 6 -ab 640000 -af volume=1+1",               // an expression
            "-codec:a:0 ac3 -ac 6 -ab 640000 -af volume=0",                 // silence
            "-codec:a:0 ac3 -ac 6 -ab 640000 -af volume=2:precision=fixed", // another precision
            "-codec:a:0 ac3 -ac 6 -ab 640000 -af volume=2 -af volume=2",    // twice
            "-codec:a:0 copy -af volume=2",                                 // a copy is not filtered
            "-codec:a:0 eac3 -ac 6 -ab 640001",                             // above the HLS cap
            "-codec:a:0 eac3 -ac 8 -ab 640000",                             // 7.1 is outside the HLS line
            "-codec:a:0 copy -ac 6 -ab 640000",                             // the options mean nothing to a copy
            "-codec:a:0 copy -codec:a:0 ac3 -ac 6 -ab 64000",               // both
        ] {
            assert!(
                matches!(route(&with(audio)), Route::Fallback(_)),
                "{audio} is left to the fallback"
            );
        }
    }

    #[test]
    fn route_the_aac_transcode_line_is_handled_with_both_ac_and_ab() {
        for audio in [
            "-codec:a:0 aac -ac 1 -ab 128000",
            "-codec:a:0 aac -ac 2 -ab 256000",
            "-codec:a:0 aac -ac 6 -ab 640000",
            "-codec:a:0 aac -profile:a aac_low -ac 2 -ab 256000",
            "-codec:a:0 aac -ac 2 -ab 256000 -ar:a:0 44100",
            "-codec:a:0 ac3 -ac 2 -ab 128000 -ar 48000",
            "-codec:a:0 aac -ac 2 -ab 256000 -af volume=2",
        ] {
            let line = REMUX.replace("-codec:a:0 copy", audio);
            assert_eq!(route(&line), Route::Handled(Family::DirectStreamHls), "{line}");
        }
    }

    #[test]
    fn route_the_aac_transcode_line_refuses_every_other_shape() {
        let with = |audio: &str| REMUX.replace("-codec:a:0 copy", audio);
        for audio in [
            "-codec:a:0 aac -ac 2",                               // no bit rate
            "-codec:a:0 aac -ab 256000",                          // no channel count
            "-codec:a:0 aac -ac 8 -ab 640000",                    // 7.1 is not served
            "-codec:a:0 aac -ac 2 -ab 256000 -ar 12345",          // AAC does not take this rate
            "-codec:a:0 aac -profile:a aac_he -ac 2 -ab 64000",   // HE-AAC
            "-codec:a:0 ac3 -profile:a aac_low -ac 2 -ab 192000", // a profile AC-3 does not have
            "-codec:a:0 copy -profile:a aac_low",                 // a copy has no profile
            "-codec:a:0 aac -codec:a:0 ac3 -ac 2 -ab 192000",     // two encoders
            "-codec:a:0 libfdk_aac -ac 2 -ab 256000",             // another AAC encoder
            "-codec:a:0 aac -ac 2 -ab 256000 -aac_coder fast",    // another coder
            "-codec:a:0 aac -ac 2 -q:a 2",                        // a quality instead of a rate
        ] {
            assert!(
                matches!(route(&with(audio)), Route::Fallback(_)),
                "{audio} is left to the fallback"
            );
        }
    }

    #[test]
    fn route_each_changed_detail_of_the_remux_line_is_fallback() {
        let cases = [
            ("-codec:a:0 copy", "-codec:a:0 aac"),
            ("-hls_segment_type fmp4", "-hls_segment_type mpegts"), // with the fMP4 init file and segment options
            ("-avoid_negative_ts disabled", "-avoid_negative_ts make_zero"),
            ("in.mkv", "-"),
            ("out/index.m3u8", "out/index.mp4"),
            ("-f hls", "-f mp4"),
            ("-map 0:a:0", "-map 0:a:999"),
            ("-threads 1", "-threads x"),
            ("-hls_time 6", "-hls_time 0"),
            ("-nostdin", "-nostdin -readrate 1"),
            ("-copyts", "-copyts -bsf:v h264_mp4toannexb"),
        ];
        for (from, to) in cases {
            let line = REMUX.replace(from, to);
            assert!(matches!(route(&line), Route::Fallback(_)), "{to}: {:?}", route(&line));
        }
    }

    #[test]
    fn route_remux_without_copy_options_is_not_all_copy() {
        let line = REMUX.replace("-codec:v:0 copy ", "");
        assert_eq!(route(&line), Route::Fallback(FallbackReason::NotAllCopy));
    }

    const TRICKPLAY: &str = "ffmpeg -hide_banner -nostdin -v error -y -progress pipe:1 -nostats -protocol_whitelist http,tcp \
        -i http://127.0.0.1:5000/media/lease -map 0:v:0 -vf fps=1/10,scale=w=320:h=-2,tile=layout=10x10 -c:v libwebp \
        -quality 70 -start_number 0 -f image2 file:/tmp/sheet%d.webp";
    const FINGERPRINT: &str = "ffmpeg -hide_banner -nostdin -v error -y -ss 0 -protocol_whitelist http,tcp \
        -i http://127.0.0.1:5000/media/lease -map 0:a:0 -c:a pcm_s16le -ac 1 -ar 11025 -t 600 -f wav file:/tmp/fp.wav";

    fn reason(line: &str) -> String {
        match route(line) {
            Route::Fallback(reason) => reason.report_text(),
            other => panic!("{line}: {other:?}"),
        }
    }

    #[test]
    fn report_text_names_the_option_parsing_stopped_at_and_nothing_else() {
        assert_eq!(
            reason("ffmpeg -i /secret/a.mkv -bogus /secret/o.m3u8"),
            "parse: unknown option -bogus"
        );
        assert_eq!(reason("ffmpeg -i a.mkv -c"), "parse: missing value for -c");
        assert_eq!(reason("ffmpeg -i"), "parse: missing value for -i");
        assert_eq!(reason("/secret/path -i a.mkv o.m3u8"), "parse: unknown program");
        assert_eq!(
            reason("ffmpeg -i a.mkv -hls_time:v:0 6 o.m3u8"),
            "parse: stream specifier on -hls_time"
        );
    }

    /// an output `sme` does not write is reported by its kind, never its path.
    #[test]
    fn report_text_names_the_kind_of_an_unsupported_output_and_never_its_path() {
        for (out, expected) in [
            ("/secret/dir/out.ts", "unsupported_output: extension .ts"),
            ("/secret/dir/out", "unsupported_output: no extension"),
            (
                "http://127.0.0.1:1/secret.m3u8",
                "unsupported_output: a protocol other than file:",
            ),
            ("pipe:1.m3u8", "unsupported_output: a pipe"),
        ] {
            let text = reason(&REMUX.replace("out/index.m3u8", out));
            assert_eq!(text, expected, "{out}");
            assert!(!text.contains("secret"), "{text}");
        }
    }

    /// an unsupported option or value is reported by the option's name; the value, the input and the output
    /// never appear.
    #[test]
    fn report_text_names_the_unsupported_option_and_never_its_value_or_a_path() {
        let cases = [
            (
                REMUX.replace("-hls_segment_type fmp4", "-hls_segment_type secret_value"),
                "unsupported_value: -hls_segment_type",
            ),
            (
                REMUX.replace("-threads 1", "-threads 1 -v secret_value"),
                "unsupported_value: -v",
            ),
            (REMUX.replace("-map 0:a:0", "-map 0:s:0"), "unsupported_value: -map"),
        ];
        for (line, expected) in cases {
            let line = line.replace("-i in.mkv", "-i /secret/path/in.mkv");
            let text = reason(&line);
            assert_eq!(text, expected, "{line}");
            assert!(!text.contains("secret") && !text.contains('/'), "{text}");
        }
        let option = reason(&REMUX.replace("-threads 1", "-threads 1 -vf scale=secret"));
        // VID-02b: `-vf` is read now, so an unserved chain is a value the engine refuses.
        assert_eq!(option, "unsupported_value: -vf");
        assert!(!option.contains("secret") && !option.contains('='), "{option}");
    }

    #[test]
    fn stratos_background_lines_route_by_family() {
        let text = reason(TRICKPLAY);
        assert!(!text.starts_with("parse"), "{text}");
        assert_eq!(route(FINGERPRINT), Route::Handled(Family::WavCut));
        assert_eq!(
            route(&FINGERPRINT.replace("-t 600 ", "")),
            Route::Handled(Family::WavCut)
        );
    }

    #[test]
    fn wav_cut_requires_the_exact_map_format_and_loopback_http() {
        for (from, to) in [
            ("-map 0:a:0", "-map 0:a:1"),
            ("-ar 11025", "-ar 48000"),
            ("-c:a", "-c:v"),
            ("127.0.0.1", "192.0.2.1"),
            ("-nostdin", ""),
        ] {
            assert!(
                matches!(route(&FINGERPRINT.replace(from, to)), Route::Fallback(_)),
                "{to}"
            );
        }
    }

    #[test]
    fn route_remux_reads_file_urls_and_whitelisted_loopback_http_only() {
        let http = "-protocol_whitelist http,tcp -i http://127.0.0.1:8096/media/lease";
        let handled = |from: &str, to: &str| matches!(route(&REMUX.replace(from, to)), Route::Handled(_));
        assert!(handled("-i in.mkv", http));
        assert!(handled("-i in.mkv", "-i file:/m/in.mkv"));
        assert!(handled("-i in.mkv", "-protocol_whitelist file -i /m/in.mkv"));
        assert!(handled("out/index.m3u8", "file:/o/index.m3u8"));
        for (name, to) in [
            (
                "no whitelist names http",
                "-i http://127.0.0.1:8096/media/lease -protocol_whitelist x",
            ),
            (
                "whitelist lacks tcp",
                "-protocol_whitelist http -i http://127.0.0.1:8096/m",
            ),
            ("not loopback", "-protocol_whitelist http,tcp -i http://10.0.0.5:8096/m"),
            ("a host name", "-protocol_whitelist http,tcp -i http://localhost:8096/m"),
            ("https", "-protocol_whitelist http,tcp,tls -i https://127.0.0.1:8096/m"),
            (
                "file with a http-only whitelist",
                "-protocol_whitelist http,tcp -i /m/in.mkv",
            ),
            ("another protocol", "-i rtsp://127.0.0.1/m.mkv"),
            // HTTP only when a whitelist names it.
            ("no whitelist at all", "-i http://127.0.0.1:8096/media/lease"),
        ] {
            assert!(
                !matches!(route(&REMUX.replace("-i in.mkv", to)), Route::Handled(_)),
                "{name}"
            );
        }
        // `file:index.m3u8` (no folder) writes what `index.m3u8` writes (measured), so it is handled.
        assert!(matches!(
            route(&REMUX.replace("out/index.m3u8", "file:index.m3u8")),
            Route::Handled(_)
        ));
        for out in ["http://127.0.0.1:1/o.m3u8", "file:", "pipe:1.m3u8"] {
            assert!(
                !matches!(route(&REMUX.replace("out/index.m3u8", out)), Route::Handled(_)),
                "{out}"
            );
        }
    }

    /// FFmpeg obeys the last of two whitelists; `sme` does not pick one.
    #[test]
    fn route_a_repeated_protocol_whitelist_falls_back_naming_the_option() {
        let remux = REMUX.replace(
            "-i in.mkv",
            "-protocol_whitelist file -protocol_whitelist http,tcp -i http://127.0.0.1:8096/m",
        );
        assert_eq!(reason(&remux), "unsupported_option: -protocol_whitelist");
        let probe = "ffprobe -v error -print_format json -show_streams -protocol_whitelist http,tcp \
            -protocol_whitelist http,tcp -i http://127.0.0.1:8096/media/lease";
        assert_eq!(reason(probe), "unsupported_option: -protocol_whitelist");
    }

    #[test]
    fn route_probe_reads_loopback_http_with_the_stratos_command() {
        let line = "ffprobe -v error -print_format json -show_format -show_streams -show_chapters \
            -protocol_whitelist http,tcp -i http://127.0.0.1:8096/media/lease";
        assert_eq!(route(line), Route::Handled(Family::Probe));
        assert!(matches!(
            route(&line.replace("127.0.0.1", "10.1.1.1")),
            Route::Fallback(_)
        ));
        assert!(matches!(route(&line.replace("http,tcp", "file")), Route::Fallback(_)));
    }

    #[test]
    fn route_unparsable_command_is_fallback_with_the_parse_error() {
        assert!(matches!(
            route("ffmpeg -i a.mkv -bogus 1 o.m3u8"),
            Route::Fallback(FallbackReason::Parse(_))
        ));
        assert!(matches!(
            route("sme -i a.mkv"),
            Route::Fallback(FallbackReason::Parse(_))
        ));
        assert!(matches!(route(""), Route::Fallback(FallbackReason::Parse(_))));
    }

    #[test]
    fn route_two_inputs_or_two_outputs_is_fallback() {
        assert_eq!(
            route(&REMUX.replace("-i in.mkv", "-i in.mkv -i b.mkv")),
            Route::Fallback(FallbackReason::WrongFileCount)
        );
        assert_eq!(
            route(&format!("{REMUX} extra.m3u8")),
            Route::Fallback(FallbackReason::WrongFileCount)
        );
    }

    #[test]
    fn route_jellyfins_progressive_mp4_copy_is_its_own_family() {
        let line = "ffmpeg -ss 00:00:05.000 -i in.mkv -map 0:0 -map 0:1 -map -0:s -codec:v:0 copy -copyts \
            -avoid_negative_ts disabled -start_at_zero -map_metadata -1 -map_chapters -1 -threads 0 -codec:a:0 copy \
            -f mp4 -movflags frag_keyframe+empty_moov+delay_moov -y out.mp4";
        assert_eq!(route(line), Route::Handled(Family::ProgressiveMp4));
        for (from, to) in [
            ("frag_keyframe+empty_moov+delay_moov", "+faststart"),
            ("-f mp4", "-f matroska"),
            ("-f mp4 ", ""),
            ("-codec:a:0 copy", "-codec:a:0 aac"),
            ("-threads 0", "-threads 0 -hls_time 6"),
        ] {
            assert!(matches!(route(&line.replace(from, to)), Route::Fallback(_)), "{to}");
        }
    }

    #[test]
    fn route_progressive_mp4_with_an_ac3_transcode_is_fallback() {
        let line = "ffmpeg -ss 00:00:05.000 -i in.mkv -map 0:0 -map 0:1 -map -0:s -codec:v:0 copy -copyts \
            -avoid_negative_ts disabled -start_at_zero -map_metadata -1 -map_chapters -1 -threads 0 \
            -codec:a:0 ac3 -ac 6 -ab 640000 -f mp4 -movflags frag_keyframe+empty_moov+delay_moov -y out.mp4";
        assert!(matches!(route(line), Route::Fallback(_)));
    }

    #[test]
    fn route_audio_only_copy_with_vn_is_handled() {
        let line = "ffmpeg -nostdin -i in.mkv -vn -threads 1 -acodec copy -f hls -max_delay 5000000 -hls_time 6 \
            -hls_segment_type fmp4 -hls_fmp4_init_filename i.mp4 -start_number 0 -hls_segment_filename s%d.mp4 \
            -hls_playlist_type vod -hls_list_size 0 -hls_segment_options movflags=+frag_discont+skip_sidx -y o.m3u8";
        assert_eq!(route(line), Route::Handled(Family::DirectStreamHls));
    }

    #[test]
    fn route_protocol_inputs_are_fallback_but_windows_drives_are_paths() {
        for url in ["concat:a.mp4|b.mp4", "rtsp://h/a.mkv", "pipe:0.mkv", "http://h/a.mp4"] {
            let line = REMUX.replace("in.mkv", url);
            assert!(
                matches!(route(&line), Route::Fallback(FallbackReason::UnsupportedInput(_))),
                "{url}"
            );
        }
        assert!(!has_protocol(r"C:\media\a.mkv"));
        assert!(!has_protocol("<in.mkv>"));
        assert!(has_protocol("concat:<a.mp4>|<b.mp4>"));
    }

    #[test]
    fn extension_ignores_case_folders_and_placeholder_bracket() {
        assert_eq!(extension("/a.b/c.MP4").as_deref(), Some("mp4"));
        assert_eq!(extension("<in.mkv>").as_deref(), Some("mkv"));
        assert_eq!(extension("noext"), None);
    }

    #[test]
    fn fallback_reason_display_and_report_text_hide_url_userinfo_and_query() {
        let in_url = "http://user:pw123@127.0.0.1:9/x?token=pw123";
        let out_url = "http://user:pw123@127.0.0.1:9/x?token=a.pw123";
        let in_reason = FallbackReason::UnsupportedInput(in_url.to_owned());
        let out_reason = FallbackReason::UnsupportedOutput(out_url.to_owned());
        let val_reason = FallbackReason::UnsupportedValue {
            option: "progress".to_owned(),
            value: in_url.to_owned(),
        };
        for text in [
            in_reason.to_string(),
            in_reason.report_text(),
            out_reason.to_string(),
            out_reason.report_text(),
            val_reason.to_string(),
            val_reason.report_text(),
        ] {
            assert!(!text.contains("pw123"), "{text}");
            assert!(!text.contains("token="), "{text}");
            assert!(!text.contains("user:"), "{text}");
        }
        assert!(in_reason.to_string().contains("http://127.0.0.1:9/x"));
        assert_eq!(out_reason.report_text(), "unsupported_output: no extension");
    }
}
