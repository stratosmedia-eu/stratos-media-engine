// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.
//! A5: prints the packets of an SCC file as `subtitles::scc::parse` reads them, one
//! `<pts>,<duration>,<size>,<pos>,MD5:<hash>` line each, the fields of the reference's
//! `ffprobe -f scc -show_data_hash MD5 -show_packets` (`N/A` for a zero duration, as ffprobe prints it), for
//! comparison with the reference.
//!
//! Usage: `cargo run -q -p sme-media --example scc_dump -- <file>`
use std::io::Write;

use sme_media::subtitles::scc;

fn main() -> std::process::ExitCode {
    let Some(path) = std::env::args_os().nth(1) else {
        eprintln!("usage: scc_dump <file>");
        return std::process::ExitCode::from(2);
    };
    let data = match std::fs::read(&path) {
        Ok(data) => data,
        Err(error) => {
            eprintln!("cannot read input: {}", error.kind());
            return std::process::ExitCode::FAILURE;
        }
    };
    let packets = match scc::parse(&data) {
        Ok(packets) => packets,
        Err(error) => {
            eprintln!("{error}");
            return std::process::ExitCode::FAILURE;
        }
    };
    let mut out = std::io::stdout().lock();
    for p in &packets {
        let duration = if p.duration_ms == 0 {
            "N/A".to_owned()
        } else {
            p.duration_ms.to_string()
        };
        let line = format!(
            "{},{duration},{},{},MD5:{}\n",
            p.pts_ms,
            p.data.len(),
            p.pos,
            sme_media::md5::hex(&p.data)
        );
        if out.write_all(line.as_bytes()).is_err() {
            return std::process::ExitCode::FAILURE;
        }
    }
    std::process::ExitCode::SUCCESS
}
