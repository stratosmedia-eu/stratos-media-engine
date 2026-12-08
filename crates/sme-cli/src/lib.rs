// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The parts of the `sme` program that tests and other crates can reach: the typed command-line parser and router
//! (CLI-01), the fallback runner (E-03), and the probe mode with its ffprobe JSON writer (CLI-03).

#![forbid(unsafe_code)]

pub mod args;
pub mod attachment_mode;
mod concat_input;
pub mod fallback;
pub mod handover;
pub mod input;
mod job_control;
pub mod keyframe_mode;
pub mod probe_json;
pub mod probe_mode;
pub mod progressive_mode;
pub mod remux_mode;
pub mod report;
pub mod route;
pub mod stream_spec;
pub mod subtitle_mode;
pub mod video_encode;
pub mod wav_mode;
#[cfg(feature = "gpl")]
pub mod x264_line;
