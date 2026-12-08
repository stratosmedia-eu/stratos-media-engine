// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The `sme` program (E-03): the command line compatible with FFmpeg's. It parses and routes every command. A
//! direct-stream HLS command the engine reproduces exactly is run by `sme_media` (CLI-04, `sme_cli::remux_mode`);
//! **every** other command, capability queries (`-version`, `-encoders`, `-decoders`, `-filters`, `-hwaccels`, `-h …`)
//! included, goes unchanged to the FFmpeg named by `SME_FFMPEG_PATH` (E-03, CLI-01 acceptance: same output, same exit
//! code), decided before any output exists. On Unix that FFmpeg replaces the `sme` process (`fallback::replace_process`). Without the setting, `-version`
//! answers with SME's own version and everything else fails closed (exit 125) with a one-line reason.
//!
//! **Probe mode** (E-03, CLI-03): started as `sme-probe` or as `sme probe …`, the arguments are ffprobe's. A probe of
//! the handled family is answered by `sme_media` when the result has every field Jellyfin reads
//! (`sme_cli::probe_mode`); everything else goes to the ffprobe named by `SME_FFPROBE_PATH`, with the same rules.

use sme_cli::fallback::{self, ENV_FFMPEG_PATH, EXIT_FALLBACK_UNAVAILABLE};
use sme_cli::handover;
use sme_cli::keyframe_mode::{self, KeyframeAnswer};
use sme_cli::probe_mode::{self, ENV_FFPROBE_PATH, ProbeAnswer};
use sme_cli::progressive_mode;
use sme_cli::remux_mode::{self, RemuxOutcome};
use sme_cli::report::{self, Mode, Record};
use sme_cli::route::{Family, Route, route_args};
use sme_cli::subtitle_mode::{self, SubtitleOutcome};
use sme_cli::wav_mode;
use sme_media::remux::run::Resume;
use std::ffi::OsString;
use std::io::Write;
use std::process::ExitCode;

fn main() -> ExitCode {
    let mut argv = std::env::args_os();
    let argv0 = argv.next();
    let args: Vec<OsString> = argv.collect();
    if let Some(probe_args) = probe_mode::probe_args(argv0.as_deref(), &args) {
        return run_probe(probe_args);
    }
    let configured = std::env::var_os(ENV_FFMPEG_PATH);
    if is_version_query(&args) && configured.is_none() {
        report::report(served(None), &args);
        println!("{}", version_text());
        return ExitCode::SUCCESS;
    }
    let route = decide("ffmpeg", &args);
    let mut reason = match &route {
        Route::Handled(_) => "no_plan".to_owned(),
        Route::Fallback(reason) => reason.report_text(),
    };
    if let Route::Handled(Family::DirectStreamHls) = route {
        let plan = utf8_command("ffmpeg", &args)
            .and_then(|full| sme_cli::args::parse_with_program(&full).ok())
            .map(|command| remux_mode::plan(&command));
        if let Some(Err(why)) = &plan {
            reason = format!("no plan: {why}");
        }
        if let Some(Ok(plan)) = plan {
            // The record is written when the run ends: only then is it known whether `sme` served the command.
            let mut resume = Resume::default();
            match remux_mode::run_cli(&plan, &mut resume) {
                RemuxOutcome::Done => {
                    report::report(served(Some(Family::DirectStreamHls)), &args);
                    return ExitCode::SUCCESS;
                }
                RemuxOutcome::Failed(reason) => {
                    if let Some(code) = midrun_hand_over(configured.as_deref(), &plan, &resume, &args, &reason) {
                        return code;
                    }
                    report::report(
                        failed(Some(Family::DirectStreamHls), remux_failed_reason(&reason)),
                        &args,
                    );
                    eprintln!("sme: {reason}");
                    return ExitCode::from(1);
                }
                // Nothing written: FFmpeg takes the command.
                RemuxOutcome::NotRun(why) => reason = format!("not run: {why}"),
            }
        }
    }
    if let Route::Handled(Family::ProgressiveMp4) = route {
        let plan = utf8_command("ffmpeg", &args)
            .and_then(|full| sme_cli::args::parse_with_program(&full).ok())
            .map(|command| progressive_mode::plan(&command));
        if let Some(Err(why)) = &plan {
            reason = format!("no plan: {why}");
        }
        if let Some(Ok(plan)) = plan {
            match progressive_mode::run(&plan) {
                RemuxOutcome::Done => {
                    report::report(served(Some(Family::ProgressiveMp4)), &args);
                    return ExitCode::SUCCESS;
                }
                RemuxOutcome::Failed(reason) => {
                    report::report(
                        failed(Some(Family::ProgressiveMp4), remux_failed_reason(&reason)),
                        &args,
                    );
                    eprintln!("sme: {reason}");
                    return ExitCode::from(1);
                }
                RemuxOutcome::NotRun(why) => reason = format!("not run: {why}"),
            }
        }
    }
    if let Route::Handled(Family::WavCut) = route
        && let Some(plan) = utf8_command("ffmpeg", &args)
            .and_then(|full| sme_cli::args::parse_with_program(&full).ok())
            .and_then(|command| wav_mode::plan(&command).ok())
    {
        match wav_mode::run(&plan) {
            RemuxOutcome::Done => {
                report::report(served(Some(Family::WavCut)), &args);
                return ExitCode::SUCCESS;
            }
            RemuxOutcome::Failed(why) => {
                report::report(failed(Some(Family::WavCut), "write_failed"), &args);
                eprintln!("sme: {why}");
                return ExitCode::from(1);
            }
            RemuxOutcome::NotRun(why) => reason = format!("not run: {why}"),
        }
    }
    if let Route::Handled(Family::SubtitleToSrt) = route {
        let plan = utf8_command("ffmpeg", &args)
            .and_then(|full| sme_cli::args::parse_with_program(&full).ok())
            .map(|command| subtitle_mode::plan(&command));
        match plan {
            Some(Ok(plan)) => match subtitle_mode::run(&plan) {
                SubtitleOutcome::Done => {
                    report::report(served(Some(Family::SubtitleToSrt)), &args);
                    return ExitCode::SUCCESS;
                }
                SubtitleOutcome::Failed(why) => {
                    report::report(failed(Some(Family::SubtitleToSrt), "write_failed"), &args);
                    eprintln!("sme: {why}");
                    return ExitCode::from(1);
                }
                SubtitleOutcome::NotRun(why) => reason = format!("not run: {why}"),
            },
            Some(Err(why)) => reason = format!("no plan: {why}"),
            None => {}
        }
    }
    if let Route::Handled(Family::SubtitleExtract) = route {
        let plan = utf8_command("ffmpeg", &args)
            .and_then(|full| sme_cli::args::parse_with_program(&full).ok())
            .map(|command| subtitle_mode::extract_plan(&command));
        match plan {
            Some(Ok(plan)) => match subtitle_mode::run_extract(&plan) {
                SubtitleOutcome::Done => {
                    report::report(served(Some(Family::SubtitleExtract)), &args);
                    return ExitCode::SUCCESS;
                }
                SubtitleOutcome::Failed(why) => {
                    report::report(failed(Some(Family::SubtitleExtract), "write_failed"), &args);
                    eprintln!("sme: {why}");
                    return ExitCode::from(1);
                }
                SubtitleOutcome::NotRun(why) => reason = format!("not run: {why}"),
            },
            Some(Err(why)) => reason = format!("no plan: {why}"),
            None => {}
        }
    }
    if let Route::Handled(Family::SubtitleEncode) = route {
        let plan = utf8_command("ffmpeg", &args)
            .and_then(|full| sme_cli::args::parse_with_program(&full).ok())
            .map(|command| subtitle_mode::encode_plan(&command));
        match plan {
            Some(Ok(plan)) => match subtitle_mode::run_encode(&plan) {
                SubtitleOutcome::Done => {
                    report::report(served(Some(Family::SubtitleEncode)), &args);
                    return ExitCode::SUCCESS;
                }
                SubtitleOutcome::Failed(why) => {
                    report::report(failed(Some(Family::SubtitleEncode), "write_failed"), &args);
                    eprintln!("sme: {why}");
                    return ExitCode::from(1);
                }
                SubtitleOutcome::NotRun(why) => reason = format!("not run: {why}"),
            },
            Some(Err(why)) => reason = format!("no plan: {why}"),
            None => {}
        }
    }
    if let Route::Handled(Family::AttachmentDump) = route {
        let plan = utf8_command("ffmpeg", &args)
            .and_then(|full| sme_cli::args::parse_with_program(&full).ok())
            .map(|command| sme_cli::attachment_mode::plan(&command));
        match plan {
            Some(Ok(plan)) => match sme_cli::attachment_mode::run(&plan) {
                sme_cli::attachment_mode::AttachmentOutcome::Done(code) => {
                    report::report(served(Some(Family::AttachmentDump)), &args);
                    return ExitCode::from(code);
                }
                sme_cli::attachment_mode::AttachmentOutcome::Failed(why) => {
                    report::report(failed(Some(Family::AttachmentDump), "write_failed"), &args);
                    eprintln!("sme: {why}");
                    return ExitCode::from(1);
                }
                sme_cli::attachment_mode::AttachmentOutcome::NotRun(why) => reason = format!("not run: {why}"),
            },
            Some(Err(why)) => reason = format!("no plan: {why}"),
            None => {}
        }
    }
    report::report(fallback(route_family(&route), &reason), &args);
    hand_over(configured.as_deref(), &args)
}

/// A streamed HLS remux failed after it started writing: FFmpeg takes over from the first segment not yet written
/// and its exit status is `sme`'s. `None` when the hand-over is not
/// possible or not proven (no fallback configured, shifted timestamps, no key frame known, a command without a unique
/// `-ss`/`-start_number`): `sme` then ends as it did before, with exit 1.
fn midrun_hand_over(
    configured: Option<&std::ffi::OsStr>,
    plan: &remux_mode::RemuxPlan,
    resume: &Resume,
    args: &[OsString],
    why: &str,
) -> Option<ExitCode> {
    // Timestamps shifted by the run (`-output_ts_offset`, a non-negative shift) are not the input's: the seek would miss.
    if plan.config.output_ts_offset_us != 0 || plan.config.make_non_negative {
        return None;
    }
    let program = std::env::current_exe()
        .ok()
        .and_then(|me| fallback::resolve(configured, &me).ok())?;
    let done = resume.listed.len();
    let next = plan.config.start_number.checked_add(u64::try_from(done).ok()?)?;
    let restarted = if done == 0 {
        // Nothing complete was written: the whole command goes to FFmpeg as it came.
        args.to_vec()
    } else {
        let start = resume
            .next_start_us?
            .checked_sub(resume.ts_seek_origin_us.unwrap_or(0))?;
        handover::restart_args(args, start, next)?
    };
    if let Some(partial) = handover::partial_segment(&plan.config.segment_pattern, next) {
        // A file `sme` made itself and did not finish; a missing file is fine.
        let _ = std::fs::remove_file(partial);
    }
    // The init segment `sme` wrote stays: the player may hold it already, and FFmpeg's differs in its encoder tag.
    let init_path = std::path::Path::new(&plan.playlist)
        .parent()
        .map(|dir| dir.join(&plan.config.init_name));
    let init = init_path.as_ref().and_then(|path| std::fs::read(path).ok());
    eprintln!("sme: {why}; handing over to FFmpeg at segment {next}");
    report::report(fallback(Some(Family::DirectStreamHls), "mid-run hand-over"), args);
    let code = match fallback::run(&program, &restarted) {
        Ok(code) => code,
        Err(err) => {
            eprintln!("sme: {err}");
            return Some(ExitCode::from(EXIT_FALLBACK_UNAVAILABLE));
        }
    };
    if code != 0 || done == 0 {
        return Some(ExitCode::from(code));
    }
    if let (Some(path), Some(bytes)) = (&init_path, &init)
        && std::fs::write(path, bytes).is_err()
    {
        eprintln!("sme: cannot restore the init segment after the hand-over");
        return Some(ExitCode::from(1));
    }
    let merged = std::fs::read_to_string(&plan.playlist)
        .ok()
        .and_then(|text| handover::merged_playlist(&resume.listed, &text, plan.config.start_number));
    match merged.map(|text| std::fs::write(&plan.playlist, text)) {
        Some(Ok(())) => Some(ExitCode::SUCCESS),
        _ => {
            eprintln!("sme: cannot complete the playlist after the hand-over");
            Some(ExitCode::from(1))
        }
    }
}

/// The record of a command `sme` served.
fn served(family: Option<Family>) -> Record<'static> {
    Record {
        mode: Mode::Served,
        family: family.map(Family::report_name),
        reason: None,
    }
}

/// The record of a command handed to the fallback.
fn fallback(family: Option<Family>, reason: &str) -> Record<'_> {
    Record {
        mode: Mode::Fallback,
        family: family.map(Family::report_name),
        reason: Some(reason),
    }
}

/// The record of a command `sme` started serving and failed.
fn failed(family: Option<Family>, reason: &'static str) -> Record<'static> {
    Record {
        mode: Mode::Failed,
        family: family.map(Family::report_name),
        reason: Some(reason),
    }
}

/// Maps a remux failure message to a short fixed code without paths, values or URLs.
fn remux_failed_reason(why: &str) -> &'static str {
    const PREFIXES: &[(&str, &str)] = &[
        ("cannot create the progress file:", "progress_write"),
        ("cannot write the progress report:", "progress_write"),
        ("writing the output failed:", "write_failed"),
        ("cannot write playlist:", "playlist_failed"),
        ("malformed at offset ", "malformed"),
        ("unsupported: ", "unsupported"),
        ("i/o error: ", "read_failed"),
        ("cannot write box: ", "build_failed"),
        ("cannot build the segment: ", "build_failed"),
        ("cannot run: ", "invalid_run"),
    ];
    PREFIXES
        .iter()
        .find_map(|&(prefix, code)| why.starts_with(prefix).then_some(code))
        .unwrap_or("remux_failed")
}

/// The family a route names, if it is one `sme` handles.
fn route_family(route: &Route) -> Option<Family> {
    match route {
        Route::Handled(family) => Some(*family),
        Route::Fallback(_) => None,
    }
}

/// Probe mode: answer a handled probe, or hand the command to the configured ffprobe.
fn run_probe(args: &[OsString]) -> ExitCode {
    let configured = std::env::var_os(ENV_FFPROBE_PATH);
    if is_version_query(args) && configured.is_none() {
        report::report(served(None), args);
        println!("{}", version_text());
        return ExitCode::SUCCESS;
    }
    let route = decide("ffprobe", args);
    let mut reason = match &route {
        Route::Handled(_) => "no_plan".to_owned(),
        Route::Fallback(reason) => reason.report_text(),
    };
    if let Route::Handled(Family::Probe) = route {
        let answer = utf8_command("ffprobe", args)
            .and_then(|full| sme_cli::args::parse_with_program(&full).ok())
            .map(|command| probe_mode::answer(&command));
        if let Some(ProbeAnswer::Fallback(why)) = &answer {
            reason = why.clone();
        }
        if let Some(ProbeAnswer::Output(output)) = answer {
            let mut stdout = std::io::stdout().lock();
            return match stdout.write_all(output.as_bytes()).and_then(|()| stdout.flush()) {
                Ok(()) => {
                    report::report(served(Some(Family::Probe)), args);
                    ExitCode::SUCCESS
                }
                Err(_) => {
                    report::report(failed(Some(Family::Probe), "stdout_write"), args);
                    ExitCode::from(1)
                }
            };
        }
    }
    if let Route::Handled(Family::KeyframeProbe) = route {
        let answer = utf8_command("ffprobe", args)
            .and_then(|full| sme_cli::args::parse_with_program(&full).ok())
            .map(|command| keyframe_mode::answer(&command));
        if let Some(KeyframeAnswer::Fallback(why)) = &answer {
            reason = why.clone();
        }
        if let Some(KeyframeAnswer::Csv(text)) = answer {
            let mut stdout = std::io::stdout().lock();
            return match stdout.write_all(text.as_bytes()).and_then(|()| stdout.flush()) {
                Ok(()) => {
                    report::report(served(Some(Family::KeyframeProbe)), args);
                    ExitCode::SUCCESS
                }
                Err(_) => {
                    report::report(failed(Some(Family::KeyframeProbe), "stdout_write"), args);
                    ExitCode::from(1)
                }
            };
        }
    }
    report::report(fallback(route_family(&route), &reason), args);
    if configured.as_deref().is_none_or(|value| value.is_empty()) {
        eprintln!("sme: {ENV_FFPROBE_PATH} is not set; no ffprobe to fall back to");
        return ExitCode::from(EXIT_FALLBACK_UNAVAILABLE);
    }
    hand_over(configured.as_deref(), args)
}

/// The argument list with `program` in front, when every argument is UTF-8.
fn utf8_command(program: &str, args: &[OsString]) -> Option<Vec<String>> {
    let mut full = vec![program.to_owned()];
    for arg in args {
        full.push(arg.to_str()?.to_owned());
    }
    Some(full)
}

fn is_version_query(args: &[OsString]) -> bool {
    matches!(args, [flag] if flag == "-version" || flag == "--version")
}

/// The route of the command for `program` (`ffmpeg` or `ffprobe`). An argument that is not UTF-8 cannot be parsed
/// and goes to the fallback.
fn decide(program: &str, args: &[OsString]) -> Route {
    match utf8_command(program, args) {
        Some(full) => route_args(&full),
        None => Route::Fallback(sme_cli::route::FallbackReason::NotUtf8),
    }
}

/// Runs the configured FFmpeg in place of `sme`; returns only when it cannot start.
fn hand_over(configured: Option<&std::ffi::OsStr>, args: &[OsString]) -> ExitCode {
    let err = match std::env::current_exe()
        .map_err(|err| fallback::FallbackError::Spawn("sme".into(), err))
        .and_then(|me| fallback::resolve(configured, &me))
    {
        Ok(program) => fallback::replace_process(&program, args),
        Err(err) => err,
    };
    eprintln!("sme: {err}");
    ExitCode::from(EXIT_FALLBACK_UNAVAILABLE)
}

/// The text printed for `-version`.
fn version_text() -> String {
    format!("sme {} ({})", sme_core::VERSION, sme_core::PRODUCT_NAME)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_text_starts_with_program_name() {
        assert_eq!(
            version_text(),
            format!("sme {} (Stratos Media Engine)", sme_core::VERSION)
        );
    }

    #[test]
    fn is_version_query_only_for_a_lone_version_flag() {
        assert!(is_version_query(&[OsString::from("-version")]));
        assert!(!is_version_query(&[OsString::from("-version"), OsString::from("x")]));
        assert!(!is_version_query(&[]));
    }

    #[test]
    fn decide_non_utf8_argument_is_a_fallback() {
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStringExt;
            let args = [OsString::from_vec(vec![0xFF, 0xFE])];
            assert_eq!(
                decide("ffmpeg", &args),
                Route::Fallback(sme_cli::route::FallbackReason::NotUtf8)
            );
        }
    }
}
