// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Matroska attachment extraction (`-dump_attachment:IDX <path>`, SUB-05): serves Jellyfin's explicit attachment
//! extraction forms (`(-dump_attachment:IDX <path>)+ -i <file> [-t 0 -f null null]`). File names come exclusively from
//! the command line, never from the media file (`security.md`). Every attachment is validated before any file is
//! created, and its `FileData` bytes are streamed in fixed-size chunks without loading the whole file.

use crate::args::{CommandLine, OptValue};
use crate::input::{Input, Location, format_url_for_output, locate, output_path, whitelist};
use crate::stream_spec::StreamSpec;
use sme_media::matroska::attachments::{MAX_ATTACHMENT_BYTES, copy_attachment_data};
use sme_media::matroska::probe::probe_detailed;
use sme_media::probe::StreamKind;
use sme_media::source::{ByteSource, ReaderSource};

/// One `-dump_attachment:IDX <path>` target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachmentTarget {
    /// The overall stream index (`IDX`, counted after all tracks).
    pub stream: usize,
    /// Destination file path from the command line.
    pub path: String,
    /// Destination formatted without userinfo or query for messages.
    pub display: String,
}

/// What an attachment extraction reads and writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachmentPlan {
    /// The Matroska input (local file or loopback HTTP).
    pub input: Location,
    /// Attachments to extract, in command order.
    pub targets: Vec<AttachmentTarget>,
    /// True when `-y` was given (overwrite existing files allowed).
    pub overwrite: bool,
    /// True when `-t 0 -f null null` was given (FFmpeg exits 0 when an A/V stream exists; without it FFmpeg exits 1).
    pub has_null_output: bool,
}

/// Outcome of running an [`AttachmentPlan`].
#[derive(Debug)]
pub enum AttachmentOutcome {
    /// All requested attachments were written; carries FFmpeg's exit code (`0` with `-t 0 -f null null`, `1` without).
    Done(u8),
    /// Nothing written; the command goes to the fallback with this reason.
    NotRun(String),
    /// Writing an output file failed (exit 1).
    Failed(String),
}

/// Maps a command that routed to [`crate::route::Family::AttachmentDump`] onto an [`AttachmentPlan`].
pub fn plan(command: &CommandLine) -> Result<AttachmentPlan, &'static str> {
    let [input] = command.inputs.as_slice() else {
        return Err("not one input");
    };
    let location = locate(&input.url, whitelist(&input.options)).ok_or("an input the engine does not read")?;
    let mut targets = Vec::new();
    for opt in &input.options {
        if opt.name != "dump_attachment" {
            continue;
        }
        let Some(StreamSpec::Index(idx)) = opt.spec else {
            return Err("attachment specifier is not an explicit stream index");
        };
        let stream = usize::try_from(idx).map_err(|_| "stream index out of range")?;
        let OptValue::Text(raw) = &opt.value else {
            return Err("missing attachment output path");
        };
        if raw.is_empty() {
            return Err("empty attachment output path");
        }
        targets.push(AttachmentTarget {
            stream,
            path: output_path(raw).ok_or("an output the engine does not write")?,
            display: format_url_for_output(raw),
        });
    }
    if targets.is_empty() {
        return Err("no attachment targets");
    }
    let overwrite = command.global.iter().any(|o| o.name == "y");
    let has_null_output = !command.outputs.is_empty();
    Ok(AttachmentPlan {
        input: location,
        targets,
        overwrite,
        has_null_output,
    })
}

/// Extracts the planned attachments, or returns [`AttachmentOutcome::NotRun`] without writing any file.
pub fn run(plan: &AttachmentPlan) -> AttachmentOutcome {
    let local_input = match &plan.input {
        Location::File(path) => Some(std::path::Path::new(path)),
        Location::Http(_) => None,
    };
    for (i, target) in plan.targets.iter().enumerate() {
        let path = std::path::Path::new(&target.path);
        let missing_parent = path
            .parent()
            .is_some_and(|dir| !dir.as_os_str().is_empty() && !dir.is_dir());
        let duplicate = plan.targets.iter().take(i).any(|prev| prev.path == target.path);
        if Some(path) == local_input || missing_parent || duplicate {
            return AttachmentOutcome::NotRun("an output cannot be created".into());
        }
        if !plan.overwrite && std::fs::symlink_metadata(path).is_ok() {
            return AttachmentOutcome::NotRun("output already exists without -y".into());
        }
    }
    let Ok(input) = Input::open(&plan.input) else {
        return AttachmentOutcome::NotRun("the input cannot be opened".into());
    };
    let Ok(mut source) = ReaderSource::new(input) else {
        return AttachmentOutcome::NotRun("the input cannot be read".into());
    };
    let mut magic = [0u8; 4];
    if source.read_exact_at(0, &mut magic).is_err() || magic != [0x1A, 0x45, 0xDF, 0xA3] {
        return AttachmentOutcome::NotRun("the input is not Matroska".into());
    }
    let Ok(probed) = probe_detailed(&mut source) else {
        return AttachmentOutcome::NotRun("the Matroska header could not be read".into());
    };
    if !probed.attachments.complete {
        return AttachmentOutcome::NotRun("attachments are incomplete or unmodelled".into());
    }
    if plan.has_null_output
        && !probed
            .tracks
            .iter()
            .any(|t| matches!(t.kind, StreamKind::Video | StreamKind::Audio))
    {
        return AttachmentOutcome::NotRun("null output requires a video or audio stream".into());
    }
    let track_count = probed.tracks.len();
    let mut resolved = Vec::with_capacity(plan.targets.len());
    for target in &plan.targets {
        let Some(att_idx) = target.stream.checked_sub(track_count) else {
            return AttachmentOutcome::NotRun("stream index is not an attachment".into());
        };
        let Some(att) = probed.attachments.files.get(att_idx) else {
            return AttachmentOutcome::NotRun("stream index is out of range".into());
        };
        if att.size > MAX_ATTACHMENT_BYTES {
            return AttachmentOutcome::NotRun("attachment exceeds size limit".into());
        }
        if !att
            .data_offset
            .checked_add(att.size)
            .is_some_and(|end| end <= source.len())
        {
            return AttachmentOutcome::NotRun("attachment data lies outside input".into());
        }
        resolved.push((target, att));
    }
    for (target, att) in resolved {
        let mut file = match std::fs::File::create(&target.path) {
            Ok(file) => file,
            Err(err) => return AttachmentOutcome::Failed(format!("{}: {err}", target.display)),
        };
        match copy_attachment_data(&mut source, att, &mut file) {
            Ok(true) => {}
            Ok(false) => {
                return AttachmentOutcome::Failed(format!("{}: attachment data could not be read", target.display));
            }
            Err(err) => return AttachmentOutcome::Failed(format!("{}: {err}", target.display)),
        }
    }
    AttachmentOutcome::Done(if plan.has_null_output { 0 } else { 1 })
}
