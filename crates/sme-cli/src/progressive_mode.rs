// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The progressive MP4 family run by the engine: Jellyfin's progressive direct play with video and audio
//! copied into one fragmented MP4 (`GetProgressiveVideoFullCommandLine`, `-f mp4 -movflags
//! frag_keyframe+empty_moov+delay_moov`, read only to learn the command), run by `sme_media::remux::progressive` over the
//! same streams, sample entries and seek as the HLS remux ([`crate::remux_mode::prepare`]). Served only where the run
//! reproduces the reference's file (byte for byte except the reference's `udta` encoder tag, which `sme` does not
//! write); everything else goes to the fallback, decided before the output file exists:
//!
//! - one input as for the HLS remux (MP4/MOV/M4V, Matroska/WebM; H.264 or HEVC with AAC, AC-3, E-AC-3 or Opus), `-ss`;
//! - `-map 0:v:0 -map 0:a:<n>` or two absolute indexes (with an optional `-map -0:s`), both copied, `-map_metadata -1`;
//! - timestamps either as they come (no `-copyts`: the input's start and `-ss` subtracted) or Jellyfin's
//!   `-copyts -avoid_negative_ts disabled -start_at_zero` (the input's start subtracted), each shift exact in every
//!   track's time scale;
//! - `-f mp4`, `-movflags frag_keyframe+empty_moov+delay_moov`, `-y`, a local `.mp4` output.

use crate::args::{CommandLine, MapSource, Opt, OptValue};
use crate::input::{Input, Location, locate, output_path, whitelist};
use crate::remux_mode::{InputOffset, Prepared, RemuxOutcome, Selection, prepare, ss_micros};
use crate::stream_spec::{StreamSpec, StreamType};
use sme_media::remux::progressive::run_progressive;
use sme_media::source::{ByteSource, ReaderSource};

/// Jellyfin's `-movflags` for a progressive MP4 (`EncodingHelper.cs`, read only); other flags change the file.
const MOVFLAGS: &str = "frag_keyframe+empty_moov+delay_moov";

/// A progressive command the engine runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProgressivePlan {
    /// Where the input is read from.
    pub input: Location,
    /// The output file.
    pub output: String,
    /// The input `-ss` in microseconds.
    pub start_us: Option<i64>,
    /// Which audio stream `-map 0:a:<n>` names.
    pub audio_index: usize,
    /// The absolute `-map` indexes (video, audio).
    pub absolute_maps: Option<[usize; 2]>,
    /// `-copyts -avoid_negative_ts disabled -start_at_zero`: the input's timeline kept, moved by its start only.
    pub copyts: bool,
    /// An explicit AAC ADTS-to-MP4 stream filter.
    pub aac_filter: bool,
}

fn text(opt: &Opt) -> Option<&str> {
    match &opt.value {
        OptValue::Text(t) => Some(t),
        _ => None,
    }
}

/// Maps a routed progressive command onto a plan, or says why the engine does not run it. Reads nothing.
pub fn plan(command: &CommandLine) -> Result<ProgressivePlan, &'static str> {
    let ([input], [output]) = (command.inputs.as_slice(), command.outputs.as_slice()) else {
        return Err("not one input and one output");
    };
    let location = locate(&input.url, whitelist(&input.options)).ok_or("an input the engine does not read")?;
    if input.options.iter().any(|o| {
        !matches!(
            o.name.as_str(),
            "analyzeduration" | "probesize" | "fflags" | "protocol_whitelist" | "ss"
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
    if command.global.iter().any(|o| o.name == "progress") {
        return Err("-progress with a progressive output");
    }
    let (mut video, mut audio, mut absolute) = (false, None, Vec::new());
    let (mut copy_video, mut copy_audio, mut drop_metadata) = (false, false, false);
    let (mut copyts, mut keep_negative, mut start_at_zero, mut mp4, mut movflags) = (false, false, false, false, false);
    let mut aac_filter = false;
    for opt in &output.options {
        match (opt.name.as_str(), &opt.value) {
            ("map", OptValue::Map(map)) => match &map.source {
                MapSource::Stream {
                    spec: Some(StreamSpec::TypeIndex(StreamType::Video, 0)),
                    ..
                } if !map.negative && !video => video = true,
                MapSource::Stream {
                    spec: Some(StreamSpec::TypeIndex(StreamType::Audio, n)),
                    ..
                } if !map.negative && audio.is_none() => {
                    audio = Some(usize::try_from(*n).map_err(|_| "an audio index that is too large")?);
                }
                MapSource::Stream {
                    spec: Some(StreamSpec::Index(i)),
                    ..
                } if !map.negative => {
                    absolute.push(usize::try_from(*i).map_err(|_| "a stream index that is too large")?)
                }
                MapSource::Stream {
                    spec: Some(StreamSpec::Type(StreamType::Subtitle)),
                    ..
                } if map.negative => {}
                _ => return Err("a map the engine does not run"),
            },
            ("c" | "codec", _) if text(opt) == Some("copy") => match opt.spec {
                Some(StreamSpec::TypeIndex(StreamType::Video, 0) | StreamSpec::Type(StreamType::Video)) => {
                    copy_video = true;
                }
                Some(StreamSpec::TypeIndex(StreamType::Audio, 0) | StreamSpec::Type(StreamType::Audio)) => {
                    copy_audio = true;
                }
                _ => return Err("a codec option the engine does not run"),
            },
            ("map_metadata", _) if text(opt) == Some("-1") => drop_metadata = true,
            ("map_chapters", _) if text(opt) == Some("-1") => {}
            ("bsf", _) if crate::route::aac_adts_filter(opt) && !aac_filter => aac_filter = true,
            ("threads" | "max_muxing_queue_size", _) => {}
            ("sn" | "dn", _) => {}
            ("copyts", _) => copyts = true,
            ("avoid_negative_ts", _) if text(opt) == Some("disabled") => keep_negative = true,
            ("start_at_zero", _) => start_at_zero = true,
            ("f", _) if text(opt) == Some("mp4") => mp4 = true,
            ("movflags", _) if text(opt).map(|t| t.strip_prefix('+').unwrap_or(t)) == Some(MOVFLAGS) => {
                movflags = true;
            }
            _ => return Err("an output option the engine does not run"),
        }
    }
    let (audio_index, absolute_maps) = match (video, audio, absolute.as_slice()) {
        (true, Some(n), []) => (n, None),
        (false, None, &[v, a]) => (0, Some([v, a])),
        _ => return Err("not exactly -map 0:v:0 -map 0:a:<n> (or two absolute indexes)"),
    };
    if !(copy_video && copy_audio) {
        return Err("video and audio not both copied");
    }
    if !drop_metadata {
        return Err("without -map_metadata -1");
    }
    if !(mp4 && movflags) {
        return Err("without -f mp4 -movflags frag_keyframe+empty_moov+delay_moov");
    }
    // Jellyfin writes the three together or none of them; each shape is measured.
    let copyts = match (copyts, keep_negative, start_at_zero) {
        (true, true, true) => true,
        (false, false, false) => false,
        _ => return Err("-copyts, -avoid_negative_ts and -start_at_zero in a mix the engine does not run"),
    };
    let output = output_path(&output.url).ok_or("an output the engine does not write")?;
    if !output.to_ascii_lowercase().ends_with(".mp4") {
        return Err("an output that is not .mp4");
    }
    if crate::route::output_blocked(command) {
        return Err("-n and an output that already exists");
    }
    Ok(ProgressivePlan {
        input: location,
        output,
        start_us,
        audio_index,
        absolute_maps,
        copyts,
        aac_filter,
    })
}

/// An output file created at its first write, so a run that stops before writing leaves nothing behind.
struct LazyFile<'a> {
    path: &'a str,
    file: Option<std::io::BufWriter<std::fs::File>>,
}

impl std::io::Write for LazyFile<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let file = match &mut self.file {
            Some(file) => file,
            None => self
                .file
                .insert(std::io::BufWriter::new(std::fs::File::create(self.path)?)),
        };
        file.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.file.as_mut().map_or(Ok(()), std::io::Write::flush)
    }
}

/// Runs a plan: [`prepare`] (before any file is written), the timestamp shift, then the progressive run.
pub fn run(plan: &ProgressivePlan) -> RemuxOutcome {
    let not_run = |what: &str, e: &dyn std::fmt::Display| RemuxOutcome::NotRun(format!("{what}: {e}"));
    let Prepared {
        mut packets,
        tracks,
        sample_bytes,
        ..
    } = match prepare(Selection {
        ts_output: false,
        input: &plan.input,
        start_us: plan.start_us,
        audio_index: plan.audio_index,
        absolute_maps: plan.absolute_maps,
        tag_hvc1: false,
        aac_filter: plan.aac_filter,
        drop_metadata: true,
        audio_only: false,
        // `-copyts -start_at_zero` subtracts the input's start; without `-copyts` the start and `-ss` (`ts_offset`).
        offset: if plan.copyts {
            InputOffset::Start
        } else {
            InputOffset::StartAndSeek
        },
        audio_decoded: false,
        video_encoded: false,
        vp9: false,
        av1: false,
    }) {
        Ok(prepared) => prepared,
        Err(outcome) => return outcome,
    };
    let mut input: Box<dyn ByteSource> = match sample_bytes {
        Some(samples) => samples,
        None => match Input::open(&plan.input).and_then(ReaderSource::new) {
            Ok(input) => Box::new(input),
            Err(e) => return not_run("cannot open the input", &e.kind()),
        },
    };
    let mut out = LazyFile {
        path: &plan.output,
        file: None,
    };
    let result = run_progressive(input.as_mut(), packets.as_mut(), &tracks, &mut out);
    let created = out.file.is_some();
    match result {
        Ok(_) => RemuxOutcome::Done,
        // Nothing written yet (the first fragment was refused): the fallback can still run the command.
        Err(e) if !created => RemuxOutcome::NotRun(e.to_string()),
        Err(e) => RemuxOutcome::Failed(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::args::parse_with_program;

    fn command(line: &str) -> CommandLine {
        let args: Vec<String> = line.split_whitespace().map(str::to_owned).collect();
        parse_with_program(&args).expect("the test line parses")
    }

    const JELLYFIN: &str = "ffmpeg -i in.mkv -map 0:0 -map 0:1 -map -0:s -codec:v:0 copy -map_metadata -1 \
        -map_chapters -1 -threads 0 -codec:a:0 copy -f mp4 -movflags frag_keyframe+empty_moov+delay_moov -y out.mp4";

    #[test]
    fn plan_reads_jellyfins_progressive_line() {
        let plan = plan(&command(JELLYFIN)).expect("planned");
        assert_eq!(plan.absolute_maps, Some([0, 1]));
        assert!(!plan.copyts);
        assert_eq!(plan.output, "out.mp4");
        let with_copyts = JELLYFIN.replace(
            "-codec:v:0 copy",
            "-codec:v:0 copy -copyts -avoid_negative_ts disabled -start_at_zero",
        );
        assert!(super::plan(&command(&with_copyts)).expect("planned").copyts);
        let seek = JELLYFIN.replace("-i in.mkv", "-ss 00:00:05.000 -i in.mkv");
        assert_eq!(super::plan(&command(&seek)).expect("planned").start_us, Some(5_000_000));
    }

    #[test]
    fn plan_refuses_every_changed_detail() {
        for (from, to) in [
            ("frag_keyframe+empty_moov+delay_moov", "frag_keyframe+empty_moov"),
            ("-f mp4", "-f mov"),
            ("-codec:a:0 copy", "-codec:a:0 aac"),
            ("-map_metadata -1", ""),
            ("-map 0:1", ""),
            ("-codec:v:0 copy", "-codec:v:0 copy -copyts"),
            ("-codec:v:0 copy", "-codec:v:0 copy -start_at_zero"),
            ("-y", ""),
            ("out.mp4", "out.mkv"),
            ("-threads 0", "-threads 0 -tag:v hvc1"),
        ] {
            let line = JELLYFIN.replace(from, to);
            assert!(plan(&command(&line)).is_err(), "{to:?}");
        }
    }
}
