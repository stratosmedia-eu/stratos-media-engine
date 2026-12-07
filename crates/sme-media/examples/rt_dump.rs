// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.
//! A4: prints a RealText file as `subtitles::realtext::parse` reads it: one `P,<pts>,<duration>,<pos>,<size>` line per
//! packet (the reference's `ffprobe -show_packets` fields, `N/A` as ffprobe prints them) and one `A,<start>,<end>,<text>`
//! line per event (the reference's `-f ass` dialogue), for comparison with the reference.
//!
//! Usage: `cargo run -q -p sme-media --example rt_dump -- <file>`
use std::io::Write;

use sme_media::subtitles::realtext;

/// ASS time `h:mm:ss.cc` from 1/100 s as the reference's ASS muxer writes it (`assenc.c`): C truncating division,
/// so a negative time prints like `0:00:-5.00`, and anything from 10 hours on as `9:59:59.99`.
fn ass_time(cs: i64) -> String {
    let (hh, mm, ss, cc) = (cs / 360_000, cs / 6000 % 60, cs / 100 % 60, cs % 100);
    if hh > 9 {
        return "9:59:59.99".to_owned();
    }
    format!("{hh}:{mm:02}:{ss:02}.{cc:02}")
}

fn main() -> std::process::ExitCode {
    let Some(path) = std::env::args_os().nth(1) else {
        eprintln!("usage: rt_dump <file>");
        return std::process::ExitCode::from(2);
    };
    let data = match std::fs::read(&path) {
        Ok(data) => data,
        Err(error) => {
            eprintln!("cannot read input: {}", error.kind());
            return std::process::ExitCode::FAILURE;
        }
    };
    let subs = match realtext::parse(&data) {
        Ok(subs) => subs,
        Err(error) => {
            eprintln!("{error}");
            return std::process::ExitCode::FAILURE;
        }
    };
    let mut out = std::io::stdout().lock();
    let na = |v: i64, none: i64| if v == none { "N/A".to_owned() } else { v.to_string() };
    for cue in &subs.cues {
        let line = format!(
            "P,{},{},{},{}\nA,{},{},{}\n",
            cue.start_cs,
            na(cue.duration_cs, 0),
            cue.text.len(),
            na(cue.pos, -1),
            ass_time(cue.start_cs),
            ass_time(cue.start_cs.saturating_add(cue.duration_cs)),
            String::from_utf8_lossy(&cue.ass_text)
        );
        if out.write_all(line.as_bytes()).is_err() {
            return std::process::ExitCode::FAILURE;
        }
    }
    std::process::ExitCode::SUCCESS
}
