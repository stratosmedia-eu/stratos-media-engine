// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2002-2006 Michael Niedermayer <michaelni@gmx.at>
// Copyright (c) 2006 Oded Shimon <ods15@ods15.dyndns.org>
// Copyright (c) Stratos Contributors. Modified: recognise decimal SI prefixes for probe budgets.
// Derived from: jellyfin-ffmpeg/libavutil/eval.c @ 7250de8375a4

//! The probe mode of `sme` (E-03 "The probe program", CLI-03): how a command is recognised as an ffprobe command, and
//! the answer to one that routed to [`crate::route::Family::Probe`].
//!
//! `sme` is in probe mode when it is started as `sme-probe` (or through a link with ffprobe's name, which SME never
//! ships), or as `sme probe …`. A handled probe reads the input with `sme_media`, and SME answers itself only when
//! the result has every field Jellyfin reads ([`crate::probe_json::missing_fields`]); any other outcome (a field not
//! probed yet, a malformed or unsupported file, an unreadable path) goes to the configured ffprobe, which prints
//! FFmpeg's exact answer or error.

use crate::args::{CommandLine, Opt, OptValue};
use crate::input::{Input, Location, locate, whitelist};
use crate::probe_json::{InputFile, Sections, missing_fields, write_default, write_json};
use sme_media::analysis::limits::{ANALYZE_US, Budget, MIN_PROBESIZE, PROBESIZE};
use sme_media::codec::CodecId;
use sme_media::probe::{AnalysisNeeded, Container, StreamKind};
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

/// Plain integer quantities and the decimal SI suffixes Jellyfin uses (`eval.c:77–133`).
/// Stay in the range where FFmpeg's double-precision option parser preserves the integer exactly.
pub(crate) fn budget_count(text: &str) -> Option<u64> {
    let (digits, scale) = if let Some(digits) = text.strip_suffix(['k', 'K']) {
        (digits, 1_000)
    } else if let Some(digits) = text.strip_suffix('M') {
        (digits, 1_000_000)
    } else if let Some(digits) = text.strip_suffix('G') {
        (digits, 1_000_000_000)
    } else {
        (text, 1)
    };
    if digits.len() > 16 || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    digits
        .parse::<u64>()
        .ok()?
        .checked_mul(scale)
        .filter(|&value| value <= 1 << 53)
}

/// The last occurrence of an option is the effective value.
pub(crate) fn budget(options: &[Opt]) -> Result<Budget, &'static str> {
    let count = |name, default| match options.iter().rev().find(|opt| opt.name == name) {
        Some(Opt {
            value: OptValue::Text(value),
            ..
        }) => budget_count(value),
        Some(_) => None,
        None => Some(default),
    };
    let default = Budget::default();
    let probesize = count("probesize", default.probesize)
        .filter(|&value| value >= MIN_PROBESIZE)
        .ok_or("unsupported -probesize")?;
    let analyzeduration = count("analyzeduration", 0)
        .and_then(|value| i64::try_from(value).ok())
        .ok_or("unsupported -analyzeduration")?;
    Ok(Budget {
        probesize,
        analyzeduration,
    })
}

/// Header probes that approximate packet analysis use the existing twofold margin for the fields that depend on it.
fn analysis_limit(needed: AnalysisNeeded, budget: Budget) -> Option<&'static str> {
    if needed
        .bytes
        .checked_mul(2)
        .is_none_or(|bytes| bytes >= budget.probesize)
    {
        return Some("the answer needs more packet bytes than -probesize allows");
    }
    let duration = if budget.analyzeduration == 0 {
        ANALYZE_US
    } else {
        budget.analyzeduration
    };
    if needed
        .micros
        .checked_mul(2)
        .is_none_or(|micros| micros >= duration as u64)
    {
        return Some("the answer needs more analysis time than -analyzeduration allows");
    }
    None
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
    let budget = match budget(&command.global) {
        Ok(budget) => budget,
        Err(reason) => return ProbeAnswer::Fallback(reason.to_owned()),
    };
    let concat = match crate::concat_input::options(&command.global) {
        Ok(options) => options,
        Err(reason) => return ProbeAnswer::Fallback(reason.to_owned()),
    };
    let protocols = whitelist(&command.global);
    let (result, size) = if let Some(options) = concat {
        let Some(Location::File(path)) = crate::concat_input::script_location(&input.url, protocols) else {
            return ProbeAnswer::Fallback("a concat script the native probe does not open".to_owned());
        };
        match crate::concat_input::probe(&path, options, budget) {
            Ok(opened) => opened,
            Err(reason) => return ProbeAnswer::Fallback(reason),
        }
    } else {
        let Some(location) = locate(&input.url, protocols) else {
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
        let result = match sme_media::probe::probe_reader_with_budget(file, budget) {
            Ok(result) => result,
            Err(err) => return ProbeAnswer::Fallback(err.to_string()),
        };
        (result, size)
    };
    let mpeg_ts = matches!(result.format.container, Container::MpegTs { .. });
    let mpeg_ps = result.format.container == Container::MpegPs;
    // A small byte budget can stop FFmpeg before video packets supply fields such as the H.264 pixel format.
    if budget.probesize < PROBESIZE
        && result.format.container == Container::Mp4
        && result
            .streams
            .iter()
            .any(|stream| stream.kind == StreamKind::Video && !stream.disposition.attached_pic)
    {
        return ProbeAnswer::Fallback("MP4 video packet analysis with -probesize below the default".to_owned());
    }
    if let Some(needed) = result.analysis_needed
        && !mpeg_ts
        && !mpeg_ps
        && let Some(reason) = analysis_limit(needed, budget)
    {
        return ProbeAnswer::Fallback(reason.to_owned());
    }
    let has_codec = |codec| result.streams.iter().any(|stream| stream.codec == codec);
    let warning = match result.format.container {
        Container::MpegTs { .. } if has_codec(CodecId::DvbTeletext) => {
            Some("MPEG-TS teletext has no observed start timestamp")
        }
        Container::MpegPs if has_codec(CodecId::DvdNav) => Some("MPEG-PS DVD navigation emits ffprobe warnings"),
        Container::Avi if result.streams.iter().all(|stream| stream.codec == CodecId::PcmS16le) => {
            Some("AVI PCM duration estimated from bitrate emits an ffprobe warning")
        }
        Container::Aac | Container::Ac3 | Container::Eac3 | Container::Dts => {
            Some("raw audio duration estimated from bitrate emits an ffprobe warning")
        }
        _ => None,
    };
    if let Some(reason) = warning
        && !command.global.iter().rev().find(|o| matches!(o.name.as_str(), "v" | "loglevel"))
            .is_some_and(|o| matches!(&o.value, OptValue::Text(level) if matches!(level.as_str(), "quiet" | "panic" | "fatal" | "error")))
    {
        return ProbeAnswer::Fallback(reason.to_owned());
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

    fn analysis_reaches(needed: AnalysisNeeded, options: &[Opt]) -> bool {
        budget(options).is_ok_and(|budget| analysis_limit(needed, budget).is_none())
    }

    #[test]
    fn jellyfin_probe_budgets_are_decimal_counts() {
        let parsed = budget(&opts(&[("analyzeduration", "200M"), ("probesize", "1G")])).expect("Jellyfin budgets");
        assert_eq!(parsed.probesize, 1_000_000_000);
        assert_eq!(parsed.analyzeduration, 200_000_000);
        assert_eq!(budget_count("2k"), Some(2000));
        assert_eq!(budget_count("2m"), None);
        assert_eq!(budget_count("1Gi"), None);
        assert_eq!(budget_count("9999999999999999G"), None);
        assert_eq!(budget_count("-1"), None);
    }

    /// The defaults are 5,000,000 bytes and 5 s; an answer is served only within half of each.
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
            analysis_reaches(needed, &opts(&[("probesize", "5M")])),
            "the decimal suffix keeps the default byte count"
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
