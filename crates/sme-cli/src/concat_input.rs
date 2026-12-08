// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2012 Nicolas George
// Copyright (c) Stratos Contributors. Modified: connected local concat scripts to the transport probe, 2026-12-08.
// Derived from: ffmpeg/libavformat/concatdec.c @ 1041abdc962f

//! Opens the concat subset explicitly selected by the command. Validate the entire script before opening its first file.

use crate::args::{Opt, OptValue};
use crate::input::{self, Location};
use sme_media::analysis::limits::Budget;
use sme_media::codec::CodecId;
use sme_media::concat;
use sme_media::probe::{Container, ProbeResult, Rational, StreamKind, TimeValue};
use sme_media::source::{ByteSource, ReaderSource, read_loadable};
use std::fs::File;
use std::path::Path;

const PATH_LIMIT: usize = 4096;
const MIN_FIRST_PROBE_US: u64 = 5_000_000;
const CLOCK: Rational = Rational { num: 1, den: 90_000 };
const UNSUPPORTED: &str = "concat input outside the local two-track transport stream subset";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Options {
    safe: bool,
}

pub(crate) fn options(options: &[Opt]) -> Result<Option<Options>, &'static str> {
    let mut format = None;
    let mut safe = None;
    for opt in options.iter().filter(|opt| matches!(opt.name.as_str(), "f" | "safe")) {
        let OptValue::Text(value) = &opt.value else {
            return Err(UNSUPPORTED);
        };
        match opt.name.as_str() {
            "f" if value == "concat" && format.is_none() => format = Some(()),
            "safe" if safe.is_none() && matches!(value.as_str(), "0" | "1") => safe = Some(value == "1"),
            _ => return Err(UNSUPPORTED),
        }
    }
    match (format, safe) {
        (None, None) => Ok(None),
        (Some(()), safe) => Ok(Some(Options {
            safe: safe.unwrap_or(true),
        })),
        _ => Err(UNSUPPORTED),
    }
}

pub(crate) fn script_location(url: &str, whitelist: Option<&str>) -> Option<Location> {
    if !cfg!(unix) || url.starts_with("file:") {
        return None;
    }
    match input::locate(url, whitelist) {
        Some(Location::File(path))
            if plain_path(&path) && ["concat", "ffconcat"].contains(&Path::new(&path).extension()?.to_str()?) =>
        {
            Some(Location::File(path))
        }
        _ => None,
    }
}

pub(crate) struct Segment {
    pub(crate) path: String,
    pub(crate) duration_us: Option<i64>,
}

pub(crate) fn read_script(path: &str, options: Options) -> Result<(u64, Vec<Segment>), String> {
    if !plain_path(path) {
        return Err(UNSUPPORTED.to_owned());
    }
    let mut source = regular_file(path)?;
    let size = source.len();
    if size > concat::MAX_SCRIPT_BYTES {
        return Err("concat script exceeds its byte limit".to_owned());
    }
    let data = read_loadable(&mut source, 0, size).map_err(|err| err.to_string())?;
    let entries = concat::parse(&data, options.safe).map_err(|err| err.to_string())?;
    let base = Path::new(path).parent().unwrap_or_else(|| Path::new(""));
    let mut segments = Vec::with_capacity(entries.len());
    for entry in entries {
        if !plain_path(&entry.name) {
            return Err(UNSUPPORTED.to_owned());
        }
        let path = base
            .join(entry.name)
            .into_os_string()
            .into_string()
            .map_err(|_| UNSUPPORTED.to_owned())?;
        if !plain_path(&path) || !transport_extension(&path) {
            return Err(UNSUPPORTED.to_owned());
        }
        segments.push(Segment {
            path,
            duration_us: entry.duration_us,
        });
    }
    if segments
        .iter()
        .try_fold(0i64, |sum, segment| sum.checked_add(segment.duration_us.unwrap_or(0)))
        .is_none()
    {
        return Err("concat durations exceed the playback timeline".to_owned());
    }
    Ok((size, segments))
}

fn plain_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= PATH_LIMIT
        && !path
            .chars()
            .any(|ch| ch.is_control() || matches!(ch, ':' | '\\' | '|' | '?' | '#' | '%'))
        && path
            .strip_prefix('/')
            .unwrap_or(path)
            .split('/')
            .all(|part| !matches!(part, "" | "." | ".."))
}

fn transport_extension(path: &str) -> bool {
    Path::new(path)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ["ts", "m2ts"].iter().any(|ok| ext.eq_ignore_ascii_case(ok)))
}

pub(crate) fn regular_file(path: &str) -> Result<ReaderSource<File>, String> {
    require_regular_file(path)?;
    let failure = |err: std::io::Error| format!("concat file: {}", err.kind());
    File::open(path).and_then(ReaderSource::new).map_err(failure)
}

pub(crate) fn require_regular_file(path: &str) -> Result<(), String> {
    if Path::new(path)
        .metadata()
        .map_err(|error| format!("concat file: {}", error.kind()))?
        .is_file()
    {
        Ok(())
    } else {
        Err("concat input is not a regular file".to_owned())
    }
}

pub(crate) fn supported_transport(probe: &ProbeResult) -> bool {
    matches!(probe.format.container, Container::MpegTs { .. })
        && probe.streams.len() == 2
        && probe.streams.iter().all(|stream| {
            stream.time_base == CLOCK
                && match stream.kind {
                    StreamKind::Video => {
                        stream.codec == CodecId::H264
                            && stream.ffprobe_extra.as_ref().and_then(|extra| extra.has_b_frames) == Some(0)
                            && stream.bit_rate.unwrap_or(0) == 0
                            && stream.avg_frame_rate.is_some()
                            && stream.r_frame_rate == stream.avg_frame_rate
                    }
                    StreamKind::Audio => stream.codec == CodecId::Ac3 && stream.sample_rate == Some(48_000),
                    _ => false,
                }
        })
        && probe.streams.iter().any(|stream| stream.kind == StreamKind::Video)
        && probe.streams.iter().any(|stream| stream.kind == StreamKind::Audio)
}

pub(crate) fn supported_budget(budget: Budget) -> bool {
    budget.probesize >= Budget::default().probesize
        && (budget.analyzeduration == 0 || budget.analyzeduration >= 5_000_000)
}

pub(crate) fn probe(path: &str, options: Options, budget: Budget) -> Result<(ProbeResult, u64), String> {
    if !supported_budget(budget) {
        return Err("concat probe requires the default analysis budgets or larger".to_owned());
    }
    let (size, entries) = read_script(path, options)?;
    let first = entries.first().ok_or(UNSUPPORTED)?;
    let mut source = regular_file(&first.path)?;
    let (mut result, aggregate_bit_rate) = concat::probe_transport(&mut source).map_err(|err| err.to_string())?;
    if !supported_transport(&result)
        || !result
            .format
            .duration
            .and_then(|time| time.in_units(1_000_000))
            .is_some_and(|duration| duration >= MIN_FIRST_PROBE_US)
    {
        return Err(UNSUPPORTED.to_owned());
    }
    // The first complete transport input supplies codec and frame-rate information before the script reaches its next file.
    let origin = result
        .format
        .start_time
        .and_then(|time| time.in_units(90_000))
        .ok_or(UNSUPPORTED)?;
    for stream in &mut result.streams {
        let extra = stream.ffprobe_extra.as_mut().ok_or(UNSUPPORTED)?;
        extra.id = None;
        extra.duration_ts = None;
        extra.start_pts = extra.start_pts.checked_sub(origin).ok_or(UNSUPPORTED)?;
        stream.duration = None;
        stream.nb_frames = None;
    }
    let duration = entries
        .iter()
        .try_fold(0i64, |sum, entry| sum.checked_add(entry.duration_us?));
    if duration.is_none() && entries.iter().all(|entry| entry.duration_us.is_some()) {
        return Err(UNSUPPORTED.to_owned());
    }
    let duration = duration
        .map(|duration| u64::try_from(duration).map_err(|_| UNSUPPORTED))
        .transpose()?;
    result.format.container = Container::Concat;
    result.format.duration = duration.map(|us| TimeValue::new(us, 1_000_000));
    result.format.start_time = Some(TimeValue::new(0, 1_000_000));
    result.format.bit_rate = match duration {
        Some(us) if us > 0 => Some((size as f64 * 8.0 * 1_000_000.0 / us as f64) as u64),
        None => aggregate_bit_rate,
        _ => None,
    };
    result.format.probe_score = Some(0);
    result.format.tags.clear();
    result.chapters.clear();
    result.analysis_needed = None;
    Ok((result, size))
}
