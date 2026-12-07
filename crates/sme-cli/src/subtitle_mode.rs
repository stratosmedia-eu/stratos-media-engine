// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The subtitle conversion family run by the engine: a command that routed to
//! [`crate::route::Family::SubtitleToSrt`], Jellyfin's `-y [-sub_charenc <charset>] -i <file> -c:s srt <out>.srt`
//! (`SubtitleEncoder.ConvertTextSubtitleToSrtInternal`). The file is converted by `sme_media::subtitles::to_srt`
//! **only when its output is proven to equal the reference's**; everything else is left unwritten and the command goes
//! to the fallback, decided before the output file exists.

use crate::args::CommandLine;
use crate::input::{Input, Location, format_url_for_output, locate, output_path, whitelist};
use crate::route::subtitle_charset;
use sme_media::limits::MAX_PROBE_MEMORY_PER_FILE;
use sme_media::source::{ByteSource, ReaderSource};
use sme_media::subtitles::charset::Charset;
use sme_media::subtitles::reencode::{
    ReencodeFailure, Target, reencode_matroska_many_diagnosed, reencode_mp4_diagnosed,
};
use sme_media::subtitles::to_srt;

/// What a conversion reads and writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubtitlePlan {
    /// The subtitle file.
    pub input: String,
    /// The `.srt` file to write.
    pub output: String,
    /// The output URL or path formatted without userinfo or query for messages.
    pub output_display: String,
    /// Decoder charset setting, if given.
    pub charset: Charset,
}

/// Why a planned conversion did not run (`NotRun`: nothing written, the fallback takes the command) or failed.
#[derive(Debug)]
pub enum SubtitleOutcome {
    /// The SubRip file is written.
    Done,
    /// Nothing written; the reason is for the log.
    NotRun(String),
    /// The output could not be written; FFmpeg fails the same way (exit 1).
    Failed(String),
}

/// Maps a command that routed to the subtitle family onto a plan.
pub fn plan(command: &CommandLine) -> Result<SubtitlePlan, &'static str> {
    let ([input], [output]) = (command.inputs.as_slice(), command.outputs.as_slice()) else {
        return Err("not one input and one output");
    };
    if crate::route::output_blocked(command) {
        return Err("-n and an output that already exists");
    }
    let Some(Location::File(input_path)) = locate(&input.url, None) else {
        return Err("an input the engine does not read");
    };
    Ok(SubtitlePlan {
        input: input_path,
        output: output_path(&output.url).ok_or("an output the engine does not write")?,
        output_display: format_url_for_output(&output.url),
        charset: subtitle_charset(&input.options).ok_or("a character set the engine does not recode")?,
    })
}

/// Converts the file, or says why not.
pub fn run(plan: &SubtitlePlan) -> SubtitleOutcome {
    let input = std::path::Path::new(&plan.input);
    let output = std::path::Path::new(&plan.output);
    // The same file, or an output folder that is not there: FFmpeg's own errors.
    if input == output
        || output
            .parent()
            .is_some_and(|dir| !dir.as_os_str().is_empty() && !dir.is_dir())
    {
        return SubtitleOutcome::NotRun("the output cannot be created".into());
    }
    let Some(extension) = input.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase) else {
        return SubtitleOutcome::NotRun("no extension".into());
    };
    match std::fs::metadata(input) {
        Ok(meta) if meta.is_file() && meta.len() <= MAX_PROBE_MEMORY_PER_FILE => {}
        _ => return SubtitleOutcome::NotRun("the input is not a readable file of a size the engine reads".into()),
    }
    let Ok(data) = std::fs::read(input) else {
        return SubtitleOutcome::NotRun("the input cannot be read".into());
    };
    let Some(srt) = to_srt::convert_with_charset(&extension, &data, plan.charset) else {
        return SubtitleOutcome::NotRun("the output is not proven equal to the reference's".into());
    };
    match std::fs::write(output, srt) {
        Ok(()) => SubtitleOutcome::Done,
        Err(err) => SubtitleOutcome::Failed(format!("{}: {err}", plan.output_display)),
    }
}

/// One file of an extraction: the track to copy and where it goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractOutput {
    /// The stream index (`-map 0:N`).
    pub stream: usize,
    /// The file to write.
    pub path: String,
    /// The output URL or path formatted without userinfo or query for messages.
    pub display: String,
}

/// What an extraction reads and writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractPlan {
    /// The Matroska or MP4 file: local, or loopback HTTP.
    pub input: Location,
    /// The outputs in command order.
    pub outputs: Vec<ExtractOutput>,
    /// The input is Matroska (its tracks are copied); otherwise MP4 (`mov_text` tracks are converted to SubRip). Read
    /// from a local file's extension; over HTTP the command's codec says it (`copy` or `srt`) and the bytes must agree.
    pub matroska: bool,
}

/// Maps a command that routed to the extraction family onto a plan.
pub fn extract_plan(command: &CommandLine) -> Result<ExtractPlan, &'static str> {
    use crate::args::{MapSource, OptValue};
    use crate::stream_spec::StreamSpec;
    let [input] = command.inputs.as_slice() else {
        return Err("not one input");
    };
    if crate::route::output_blocked(command) {
        return Err("-n and an output that already exists");
    }
    let location = locate(&input.url, whitelist(&input.options)).ok_or("an input the engine does not read")?;
    let mut outputs = Vec::with_capacity(command.outputs.len());
    for output in &command.outputs {
        let stream = output
            .options
            .iter()
            .find_map(|o| match &o.value {
                OptValue::Map(m) => match m.source {
                    MapSource::Stream {
                        file: 0,
                        spec: Some(StreamSpec::Index(i)),
                    } => usize::try_from(i).ok(),
                    _ => None,
                },
                _ => None,
            })
            .ok_or("an output without a stream")?;
        outputs.push(ExtractOutput {
            stream,
            path: output_path(&output.url).ok_or("an output the engine does not write")?,
            display: format_url_for_output(&output.url),
        });
    }
    let matroska = match &location {
        Location::File(path) => matroska_name(path),
        Location::Http(_) => command.outputs.first().is_some_and(|output| {
            output.options.iter().any(|o| {
                matches!(o.name.as_str(), "c" | "codec") && matches!(&o.value, OptValue::Text(t) if t == "copy")
            })
        }),
    };
    Ok(ExtractPlan {
        input: location,
        outputs,
        matroska,
    })
}

/// Copies supported text and PGS tracks, or says why not. Nothing is written unless every track is one the engine copies exactly.
pub fn run_extract(plan: &ExtractPlan) -> SubtitleOutcome {
    use sme_media::subtitles::extract::{extract_matroska, extract_mp4_srt};
    let input = local_path(&plan.input);
    // The same file twice, an output over the input or a folder that is not there: FFmpeg's own errors or behaviour.
    for (i, out) in plan.outputs.iter().enumerate() {
        let path = std::path::Path::new(&out.path);
        let missing = path.parent().is_some_and(|d| !d.as_os_str().is_empty() && !d.is_dir());
        let twice = plan.outputs.iter().take(i).any(|o| o.path == out.path);
        if Some(path) == input || missing || twice {
            return SubtitleOutcome::NotRun("an output cannot be created".into());
        }
    }
    let mut source = match open(&plan.input, Some(plan.matroska)) {
        Ok(opened) => opened.0,
        Err(outcome) => return outcome,
    };
    let streams: Vec<usize> = plan.outputs.iter().map(|o| o.stream).collect();
    let files = if plan.matroska {
        extract_matroska(&mut source, &streams)
    } else {
        extract_mp4_srt(&mut source, &streams).map(|files| files.into_iter().map(|f| ("srt", f)).collect())
    };
    let Some(files) = files else {
        return SubtitleOutcome::NotRun("a track is not one the engine writes exactly".into());
    };
    for (out, (extension, _)) in plan.outputs.iter().zip(&files) {
        let wanted = std::path::Path::new(&out.path).extension().and_then(|e| e.to_str());
        if wanted.map(str::to_ascii_lowercase).as_deref() != Some(*extension) {
            return SubtitleOutcome::NotRun("the output name does not match the track".into());
        }
    }
    for (out, (_, bytes)) in plan.outputs.iter().zip(&files) {
        if let Err(err) = std::fs::write(&out.path, bytes) {
            return SubtitleOutcome::Failed(format!("{}: {err}", out.display));
        }
    }
    SubtitleOutcome::Done
}

/// One file a re-encoding writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncodeOutput {
    /// The stream index (`-map 0:N`).
    pub stream: usize,
    /// The file to write.
    pub output: String,
    /// The output URL or path formatted without userinfo or query for messages.
    pub display: String,
    /// The format written (`-c:s`).
    pub target: Target,
}

/// What a re-encoding reads and writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncodePlan {
    /// The Matroska or MP4 file: local, or loopback HTTP.
    pub input: Location,
    /// The files written, in command order (Stratos writes up to four in one pass, mail 2026-11-02 shape 2).
    pub outputs: Vec<EncodeOutput>,
    /// The input is Matroska; otherwise MP4 (`mov_text`). `None` over HTTP: read from the first bytes.
    pub matroska: Option<bool>,
}

/// Maps a command that routed to the re-encoding family onto a plan.
pub fn encode_plan(command: &CommandLine) -> Result<EncodePlan, &'static str> {
    use crate::args::{MapSource, OptValue};
    use crate::stream_spec::StreamSpec;
    let [input] = command.inputs.as_slice() else {
        return Err("not one input");
    };
    if command.outputs.is_empty() {
        return Err("no output");
    }
    if crate::route::output_blocked(command) {
        return Err("-n and an output that already exists");
    }
    let location = locate(&input.url, whitelist(&input.options)).ok_or("an input the engine does not read")?;
    let mut outputs = Vec::with_capacity(command.outputs.len());
    for output in &command.outputs {
        let stream = output
            .options
            .iter()
            .find_map(|o| match &o.value {
                OptValue::Map(m) => match m.source {
                    MapSource::Stream {
                        file: 0,
                        spec: Some(StreamSpec::Index(i)),
                    } => usize::try_from(i).ok(),
                    _ => None,
                },
                _ => None,
            })
            .ok_or("an output without a stream")?;
        let codec = output
            .options
            .iter()
            .find(|o| matches!(o.name.as_str(), "c" | "codec"))
            .and_then(|o| match &o.value {
                OptValue::Text(t) => Some(t.as_str()),
                _ => None,
            });
        let target = match codec {
            Some("webvtt") => Target::WebVtt,
            Some("subrip") => Target::SubRip,
            Some("ass") => Target::Ass,
            _ => return Err("a codec the engine does not write"),
        };
        outputs.push(EncodeOutput {
            stream,
            output: output_path(&output.url).ok_or("an output the engine does not write")?,
            display: format_url_for_output(&output.url),
            target,
        });
    }
    let matroska = match &location {
        Location::File(path) => Some(matroska_name(path)),
        Location::Http(_) => None,
    };
    Ok(EncodePlan {
        input: location,
        outputs,
        matroska,
    })
}

/// Re-encodes the tracks, or says why not. Nothing is written unless every track is one the engine writes exactly:
/// all files are made in memory first, so a track left to the fallback leaves no file behind.
pub fn run_encode(plan: &EncodePlan) -> SubtitleOutcome {
    let input = local_path(&plan.input);
    // The same file, an output over the input, or an output folder that is not there: FFmpeg's own errors.
    for (i, out) in plan.outputs.iter().enumerate() {
        let path = std::path::Path::new(&out.output);
        let missing = path
            .parent()
            .is_some_and(|dir| !dir.as_os_str().is_empty() && !dir.is_dir());
        let twice = plan.outputs.iter().take(i).any(|o| o.output == out.output);
        if input == Some(path) || missing || twice {
            return SubtitleOutcome::NotRun("an output cannot be created".into());
        }
    }
    let (mut source, matroska) = match open(&plan.input, plan.matroska) {
        Ok(opened) => opened,
        Err(outcome) => return outcome,
    };
    // The Matroska clusters are read in one pass for all mapped outputs, including on loopback HTTP.
    let files = if matroska {
        let wanted: Vec<_> = plan.outputs.iter().map(|out| (out.stream, out.target)).collect();
        reencode_matroska_many_diagnosed(&mut source, &wanted)
    } else {
        plan.outputs
            .iter()
            .enumerate()
            .map(|(index, out)| {
                reencode_mp4_diagnosed(&mut source, out.stream, out.target).map_err(|reason| ReencodeFailure {
                    output: Some(index),
                    reason,
                })
            })
            .collect()
    };
    let files = match files {
        Ok(files) => files,
        Err(failure) => {
            let reason = match failure.output {
                Some(index) => format!("output {index} ({})", failure.reason),
                None => failure.reason.to_owned(),
            };
            return SubtitleOutcome::NotRun(reason);
        }
    };
    // Every track is held until all are written; their sum is limited like one open file's memory (security.md).
    let held = files
        .iter()
        .try_fold(0u64, |sum, file| sum.checked_add(u64::try_from(file.len()).ok()?));
    if !held.is_some_and(|held| held <= MAX_PROBE_MEMORY_PER_FILE) {
        return SubtitleOutcome::NotRun("the outputs together are larger than the engine holds".into());
    }
    for (out, bytes) in plan.outputs.iter().zip(&files) {
        if let Err(err) = std::fs::write(&out.output, bytes) {
            return SubtitleOutcome::Failed(format!("{}: {err}", out.display));
        }
    }
    SubtitleOutcome::Done
}

/// True for a file name that FFmpeg's extension list gives the Matroska demuxer among the inputs these lines take.
fn matroska_name(path: &str) -> bool {
    matches!(
        std::path::Path::new(path)
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref(),
        Some("mkv" | "mka" | "webm")
    )
}

/// The local path of an input, `None` over HTTP (which no output can overwrite).
fn local_path(location: &Location) -> Option<&std::path::Path> {
    match location {
        Location::File(path) => Some(std::path::Path::new(path)),
        Location::Http(_) => None,
    }
}

/// Opens the input and says whether it is Matroska. `expected` is what the command implies (`None`: nothing). Over
/// HTTP the container is read from the first bytes (the EBML header ID `1A 45 DF A3` is Matroska, anything else is
/// handed to the MP4 reader, which refuses what it does not know); a container that is not the expected one leaves the
/// command to the fallback.
fn open(location: &Location, expected: Option<bool>) -> Result<(ReaderSource<Input>, bool), SubtitleOutcome> {
    let Ok(input) = Input::open(location) else {
        return Err(SubtitleOutcome::NotRun("the input cannot be opened".into()));
    };
    let Ok(mut source) = ReaderSource::new(input) else {
        return Err(SubtitleOutcome::NotRun("the input cannot be read".into()));
    };
    let matroska = match (location, expected) {
        (Location::File(_), Some(known)) => known,
        _ => {
            let mut magic = [0u8; 4];
            let found = source.read_exact_at(0, &mut magic).is_ok() && magic == [0x1A, 0x45, 0xDF, 0xA3];
            if expected.is_some_and(|wanted| wanted != found) {
                return Err(SubtitleOutcome::NotRun(
                    "the input is not the container the codec implies".into(),
                ));
            }
            found
        }
    };
    Ok((source, matroska))
}
