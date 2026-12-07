// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.
//! A2: prints the PES packets of an MPEG-TS/M2TS file as `ts_demux` returns them, one CSV line each
//! (`pid,pts,dts,size,pos,corrupt`), for the comparison with the reference's `ffprobe -show_packets`
//!.
//!
//! Usage: `cargo run -q -p sme-media --example ts_dump -- <file> [mode]`
//!
//! A3: with a `mode` the lines get a seventh column, an FNV-1a hash of the packet bytes, and the file is demuxed
//! in memory (`mem`) or read and fed to `TsStreamDemuxer` in chunks of `1`, `188`, `4096`, any other number of
//! bytes, or random sizes up to 9000 (`random`), so the outputs can be diffed.
use std::io::{Read, Write};

use sme_media::ts_demux::{TsDemuxer, TsPacket, TsStreamDemuxer};

/// FNV-1a over the packet bytes: enough to tell two outputs apart in a comparison script.
fn fnv1a(data: &[u8]) -> u64 {
    data.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// Feeds the file to the streaming demuxer in chunks; `None` chunk size = random sizes (xorshift32, seed 1).
fn stream(path: &std::ffi::OsStr, chunk: Option<usize>) -> Result<Vec<TsPacket>, String> {
    let mut file = std::fs::File::open(path).map_err(|e| format!("cannot read input: {}", e.kind()))?;
    let mut demuxer = TsStreamDemuxer::new();
    let mut out = Vec::new();
    let mut buf = vec![0u8; 9000];
    let mut seed = 1u32;
    loop {
        let size = chunk.unwrap_or_else(|| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            usize::try_from(seed).unwrap_or(1) % 9000 + 1
        });
        let piece = buf.get_mut(..size.clamp(1, 9000)).unwrap_or_default();
        let n = file
            .read(piece)
            .map_err(|e| format!("cannot read input: {}", e.kind()))?;
        if n == 0 {
            break;
        }
        demuxer
            .push(piece.get(..n).unwrap_or_default())
            .map_err(|e| e.to_string())?;
        while let Some(packet) = demuxer.next_packet().map_err(|e| e.to_string())? {
            out.push(packet);
        }
    }
    demuxer.finish();
    while let Some(packet) = demuxer.next_packet().map_err(|e| e.to_string())? {
        out.push(packet);
    }
    Ok(out)
}

fn main() -> std::process::ExitCode {
    let Some(path) = std::env::args_os().nth(1) else {
        eprintln!("usage: ts_dump <file>");
        return std::process::ExitCode::from(2);
    };
    let mode = std::env::args().nth(2);
    // `raw=<pid>`: the payload bytes of one PID back to back, to compare with the reference's `-c copy -f data`.
    let raw_pid = mode
        .as_deref()
        .and_then(|m| m.strip_prefix("raw="))
        .and_then(|p| p.parse::<u16>().ok());
    let chunk = match mode.as_deref() {
        Some(m) if m.starts_with("raw=") => Some(0),
        None | Some("mem") => Some(0),
        Some("random") => None,
        Some(n) => match n.parse::<usize>() {
            Ok(n) if n > 0 => Some(n),
            _ => {
                eprintln!("mode: mem, random or a chunk size");
                return std::process::ExitCode::from(2);
            }
        },
    };
    let packets = if chunk == Some(0) {
        match in_memory(&path) {
            Ok(packets) => packets,
            Err(error) => {
                eprintln!("{error}");
                return std::process::ExitCode::FAILURE;
            }
        }
    } else {
        match stream(&path, chunk) {
            Ok(packets) => packets,
            Err(error) => {
                eprintln!("{error}");
                return std::process::ExitCode::FAILURE;
            }
        }
    };
    let mut out = std::io::stdout().lock();
    if let Some(pid) = raw_pid {
        for packet in packets.iter().filter(|p| p.pid == pid) {
            if out.write_all(&packet.data).is_err() {
                return std::process::ExitCode::FAILURE;
            }
        }
        return std::process::ExitCode::SUCCESS;
    }
    let text = |v: Option<u64>| v.map_or_else(|| "N/A".to_owned(), |v| v.to_string());
    for packet in packets {
        let hash = if mode.is_some() {
            format!(",{:016x}", fnv1a(&packet.data))
        } else {
            String::new()
        };
        if writeln!(
            out,
            "{},{},{},{},{},{}{hash}",
            packet.pid,
            text(packet.pts),
            text(packet.dts),
            packet.data.len(),
            packet.pos,
            u8::from(packet.corrupt)
        )
        .is_err()
        {
            return std::process::ExitCode::FAILURE;
        }
    }
    std::process::ExitCode::SUCCESS
}

/// The in-memory walk over the whole file.
fn in_memory(path: &std::ffi::OsStr) -> Result<Vec<TsPacket>, String> {
    let data = match std::fs::read(path) {
        Ok(data) => data,
        Err(error) => return Err(format!("cannot read input: {}", error.kind())),
    };
    let mut demuxer = TsDemuxer::new(&data).map_err(|e| e.to_string())?;
    Ok(demuxer.packets())
}
