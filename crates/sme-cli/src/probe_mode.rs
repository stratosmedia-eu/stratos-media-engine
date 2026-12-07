// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The probe mode of `sme` (E-03 "The probe program", CLI-03): how a command is recognised as an ffprobe command, and
//! the answer to one that routed to [`crate::route::Family::Probe`].
//!
//! `sme` is in probe mode when it is started as `sme-probe` (or through a link with ffprobe's name, which SME never
//! ships), or as `sme probe …`. A handled probe reads the input with `sme_media`, and SME answers itself only when
//! the result has every field Jellyfin reads ([`crate::probe_json::missing_fields`]); any other outcome (a field not
//! probed yet, a malformed or unsupported file, an unreadable path) goes to the configured ffprobe, which prints
//! FFmpeg's exact answer or error.

use crate::args::{CommandLine, Opt, OptValue};
use crate::input::{Input, locate, whitelist};
use crate::probe_json::{InputFile, Sections, missing_fields, write_default, write_json};
use sme_media::probe::AnalysisNeeded;
use std::ffi::{OsStr, OsString};
use std::io::{Seek, SeekFrom};
use std::path::Path;

/// The environment variable that names the ffprobe the probe mode falls back to (set by the admin; same rules as
/// `SME_FFMPEG_PATH`: a path, never `sme` itself).
pub const ENV_FFPROBE_PATH: &str = "SME_FFPROBE_PATH";

/// The first argument that selects probe mode (`sme probe …`).
pub const PROBE_SUBCOMMAND: &str = "probe";

/// The program names that start `sme` in probe mode: `sme-probe` (shipped) and ffprobe's name (a link the user made).
const PROBE_PROGRAM_NAMES: &[&str] = &["sme-probe", "ffprobe"];

/// The ffprobe arguments when `sme` runs in probe mode (the arguments after the program name, without `probe`), or
/// `None` in ffmpeg mode. `argv0` is the name `sme` was started by.
pub fn probe_args<'a>(argv0: Option<&OsStr>, args: &'a [OsString]) -> Option<&'a [OsString]> {
    let called = argv0
        .map(Path::new)
        .and_then(Path::file_stem)
        .and_then(OsStr::to_str)
        .unwrap_or_default();
    if PROBE_PROGRAM_NAMES.contains(&called) {
        return Some(args);
    }
    match args.split_first() {
        Some((first, rest)) if first == PROBE_SUBCOMMAND => Some(rest),
        _ => None,
    }
}

/// ffprobe's default `-probesize` in bytes (libavformat/options_table.h:39); smaller than 32 is refused there.
const DEFAULT_PROBESIZE: u64 = 5_000_000;
/// The smallest `-probesize` ffprobe accepts (libavformat/options_table.h:39).
const MIN_PROBESIZE: u64 = 32;
/// The analysis duration in microseconds when `-analyzeduration` is 0 or absent (libavformat/demux.c:2640).
const DEFAULT_ANALYZE_MICROS: u64 = 5_000_000;

/// The value of a numeric option among `options` (the last one, as FFmpeg applies them in order), `default` when
/// absent, `None` when it is not a plain number.
fn number(options: &[Opt], name: &str, default: u64) -> Option<u64> {
    match options.iter().rev().find(|o| o.name == name).map(|o| &o.value) {
        None => Some(default),
        Some(OptValue::Text(text)) => text.parse().ok(),
        Some(_) => None,
    }
}

/// True when ffprobe's stream analysis, with the command's `-probesize` and `-analyzeduration`, reads at least twice
/// what the answer depends on. The probe bounds what the analysis reads rather than replaying it, so a
/// served answer keeps that margin; one that needs more goes to ffprobe.
fn analysis_reaches(needed: AnalysisNeeded, options: &[Opt]) -> bool {
    let probesize = number(options, "probesize", DEFAULT_PROBESIZE);
    let analyze = number(options, "analyzeduration", 0).map(|us| if us == 0 { DEFAULT_ANALYZE_MICROS } else { us });
    match (probesize, analyze) {
        (Some(bytes), Some(micros)) => {
            bytes >= MIN_PROBESIZE
                && needed.bytes.checked_mul(2).is_some_and(|b| b < bytes)
                && needed.micros.checked_mul(2).is_some_and(|m| m < micros)
        }
        _ => false,
    }
}

/// What `sme` does with a handled probe command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProbeAnswer {
    /// Write the selected probe output on stdout and exit 0.
    Output(String),
    /// Hand the command to the configured ffprobe; the reason is for the log only.
    Fallback(String),
}

/// Answers a parsed ffprobe command whose route is [`crate::route::Family::Probe`] (one local input).
pub fn answer(command: &CommandLine) -> ProbeAnswer {
    let Some(input) = command.inputs.first() else {
        return ProbeAnswer::Fallback("no input".to_owned());
    };
    let Some(location) = locate(&input.url, whitelist(&command.global)) else {
        return ProbeAnswer::Fallback("an input the probe does not read itself".to_owned());
    };
    let mut file = match Input::open(&location) {
        Ok(file) => file,
        Err(err) => return ProbeAnswer::Fallback(format!("cannot open the input: {}", err.kind())),
    };
    let size = match file.seek(SeekFrom::End(0)) {
        Ok(size) => size,
        Err(err) => return ProbeAnswer::Fallback(format!("cannot read the input's size: {}", err.kind())),
    };
    if let Err(err) = file.seek(SeekFrom::Start(0)) {
        return ProbeAnswer::Fallback(format!("cannot rewind the input: {}", err.kind()));
    }
    let result = match sme_media::probe_reader(file) {
        Ok(result) => result,
        Err(err) => return ProbeAnswer::Fallback(err.to_string()),
    };
    let mpeg_ts = matches!(result.format.container, sme_media::probe::Container::MpegTs { .. });
    let mpeg_ps = matches!(result.format.container, sme_media::probe::Container::MpegPs);
    if (mpeg_ts || mpeg_ps)
        && (number(&command.global, "probesize", DEFAULT_PROBESIZE) != Some(DEFAULT_PROBESIZE)
            || number(&command.global, "analyzeduration", 0) != Some(0))
    {
        return ProbeAnswer::Fallback(
            if mpeg_ts {
                "MPEG-TS analysis limits differ from the defaults"
            } else {
                "MPEG-PS analysis limits differ from the defaults"
            }
            .to_owned(),
        );
    }
    if let Some(needed) = result.analysis_needed
        && !mpeg_ts
        && !mpeg_ps
        && !analysis_reaches(needed, &command.global)
    {
        return ProbeAnswer::Fallback("the answer depends on how far ffprobe's analysis reads".to_owned());
    }
    // ffprobe warns when the bounded TS end scan finds a PMT-only teletext stream.
    if mpeg_ts
        && result.streams.iter().any(|stream| stream.codec == sme_media::codec::CodecId::DvbTeletext)
        && !command.global.iter().rev().find(|o| matches!(o.name.as_str(), "v" | "loglevel"))
            .is_some_and(|o| matches!(&o.value, OptValue::Text(level) if matches!(level.as_str(), "quiet" | "panic" | "fatal" | "error")))
    {
        return ProbeAnswer::Fallback("MPEG-TS teletext has no observed start timestamp".to_owned());
    }
    let json = command
        .global
        .iter()
        .rev()
        .find(|o| matches!(o.name.as_str(), "of" | "print_format"))
        .is_some_and(|o| matches!(&o.value, OptValue::Text(value) if value == "json"));
    if !json && !mpeg_ts {
        return ProbeAnswer::Fallback("the default writer requires a supported MPEG-TS file".to_owned());
    }
    let sections = Sections::of(command);
    let missing = missing_fields(&result, sections);
    if !missing.is_empty() {
        return ProbeAnswer::Fallback(format!("not probed yet: {}", missing.join(", ")));
    }
    let input = InputFile {
        filename: &input.url,
        size,
    };
    ProbeAnswer::Output(if json {
        write_json(&result, sections, input)
    } else {
        write_default(&result, sections, input)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os(args: &[&str]) -> Vec<OsString> {
        args.iter().map(OsString::from).collect()
    }

    fn opts(pairs: &[(&str, &str)]) -> Vec<Opt> {
        pairs
            .iter()
            .map(|(name, value)| Opt {
                name: (*name).to_owned(),
                spec: None,
                value: OptValue::Text((*value).to_owned()),
            })
            .collect()
    }

    /// the defaults are 5,000,000 bytes and 5 s; an answer is served only within half of each.
    #[test]
    fn analysis_reaches_twice_what_the_answer_needs_with_the_command_limits() {
        let needed = AnalysisNeeded {
            bytes: 10_000,
            micros: 300_000,
        };
        assert!(analysis_reaches(needed, &[]));
        assert!(
            analysis_reaches(needed, &opts(&[("analyzeduration", "3000000")])),
            "Jellyfin's 3 s"
        );
        assert!(
            analysis_reaches(needed, &opts(&[("analyzeduration", "0")])),
            "0 is the default"
        );
        assert!(analysis_reaches(needed, &opts(&[("probesize", "20001")])));
        assert!(!analysis_reaches(needed, &opts(&[("probesize", "20000")])));
        assert!(!analysis_reaches(needed, &opts(&[("analyzeduration", "600000")])));
        assert!(analysis_reaches(needed, &opts(&[("analyzeduration", "600001")])));
        assert!(
            !analysis_reaches(needed, &opts(&[("probesize", "31")])),
            "ffprobe refuses it"
        );
        assert!(
            !analysis_reaches(needed, &opts(&[("probesize", "5M")])),
            "not a plain number"
        );
        let big = AnalysisNeeded {
            bytes: 2_500_000,
            micros: 0,
        };
        assert!(!analysis_reaches(big, &[]), "half of the default probesize is the most");
    }

    #[test]
    fn probe_args_by_program_name_or_subcommand() {
        let args = os(&["-v", "warning", "-i", "a.mp4"]);
        assert_eq!(
            probe_args(Some(OsStr::new("/usr/lib/sme/sme-probe")), &args),
            Some(&args[..])
        );
        assert_eq!(probe_args(Some(OsStr::new("ffprobe")), &args), Some(&args[..]));
        assert_eq!(probe_args(Some(OsStr::new("ffprobe.exe")), &args), Some(&args[..]));
        assert_eq!(probe_args(Some(OsStr::new("/usr/bin/sme")), &args), None);
        assert_eq!(probe_args(None, &args), None);
        let sub = os(&["probe", "-i", "a.mp4"]);
        assert_eq!(probe_args(Some(OsStr::new("sme")), &sub), Some(&sub[1..]));
        // Only the first argument selects the mode; `probe` later is an ordinary value.
        let late = os(&["-i", "probe"]);
        assert_eq!(probe_args(Some(OsStr::new("sme")), &late), None);
    }
}
