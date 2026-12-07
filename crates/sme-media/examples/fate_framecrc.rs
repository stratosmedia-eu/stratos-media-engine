// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.
//! FATE-02: prints the packets of a Matroska/WebM file as `MatroskaPacketSource` returns them, in the layout of
//! FFmpeg's `framecrc` muxer (`-c copy`): one `#tb <stream>: <num>/<den>` line per stream, then one line
//! `stream, dts, pts, duration, size, 0x<adler32>` per packet. `scripts/corpus/fate.py` compares the lines with
//! `tests/ref/fate/matroska-*` of the fate-suite.
//!
//! Usage: `fate_framecrc <file> <all|a|v|s>` (which streams are copied: every one, or the audio, video or subtitle ones).
//!
//! The checksum is `av_adler32_update(0, data, size)` (seed 0, not 1) as `libavformat/framehash.c` uses it. A file
//! whose selected track has `ContentEncodings` (zlib, bzip2, LZO, header stripping) is refused with exit code 3: the
//! packet source returns the stored bytes and does not undo the compression, so the checksum would not match.
use std::io::Write;
use std::process::ExitCode;

use sme_media::matroska::probe::probe_detailed;
use sme_media::probe::StreamKind;
use sme_media::remux::mkv_source::MatroskaPacketSource;
use sme_media::remux::session::PacketSource;
use sme_media::source::{ByteSource, ReaderSource};

/// The modulus of Adler-32.
const MOD_ADLER: u32 = 65_521;

/// `av_adler32_update(adler, data)`: the same sums as zlib's, but FFmpeg's framehash starts them at 0.
fn adler32(mut adler: u32, data: &[u8]) -> u32 {
    let mut a = adler & 0xffff;
    let mut b = adler >> 16;
    for byte in data {
        a = (a + u32::from(*byte)) % MOD_ADLER;
        b = (b + a) % MOD_ADLER;
    }
    adler = (b << 16) | a;
    adler
}

fn gcd(a: u64, b: u64) -> u64 {
    if b == 0 { a } else { gcd(b, a % b) }
}

fn run(path: &std::ffi::OsStr, which: &str) -> Result<(), (u8, String)> {
    let fail = |code: u8| move |e: String| (code, e);
    let file = std::fs::File::open(path).map_err(|e| (2, format!("cannot read input: {}", e.kind())))?;
    let mut source = ReaderSource::new(file).map_err(|e| (2, format!("cannot read input: {}", e.kind())))?;
    let probed = probe_detailed(&mut source)
        .map_err(|e| e.to_string())
        .map_err(fail(1))?;
    let wanted: Vec<usize> = probed
        .probe
        .streams
        .iter()
        .filter(|s| match which {
            "a" => s.kind == StreamKind::Audio,
            "v" => s.kind == StreamKind::Video,
            "s" => s.kind == StreamKind::Subtitle,
            _ => true,
        })
        .map(|s| s.index)
        .collect();
    if wanted.is_empty() {
        return Err((1, "no stream of that kind".to_owned()));
    }
    if wanted
        .iter()
        .any(|&i| probed.tracks.get(i).is_some_and(|t| t.content_encoded))
    {
        return Err((
            3,
            "a selected track has ContentEncodings (compression); the packet source does not undo it".to_owned(),
        ));
    }
    let mut packets = MatroskaPacketSource::open(&mut source, &wanted)
        .map_err(|e| e.to_string())
        .map_err(fail(1))?;
    let tb = packets.time_base();
    let g = gcd(tb.num, tb.den).max(1);
    let mut out = std::io::stdout().lock();
    for n in 0..wanted.len() {
        writeln!(out, "#tb {n}: {}/{}", tb.num / g, tb.den / g).map_err(|e| (2, e.to_string()))?;
    }
    while let Some(p) = packets.next_packet().map_err(|e| e.to_string()).map_err(fail(1))? {
        let Some(n) = wanted.iter().position(|&i| i == p.stream) else {
            continue;
        };
        let mut data = vec![0u8; usize::try_from(p.data.size).map_err(|e| (1, e.to_string()))?];
        source
            .read_exact_at(p.data.offset, &mut data)
            .map_err(|e| (1, e.to_string()))?;
        let pts = p.pts.unwrap_or(i64::MIN);
        writeln!(
            out,
            "{n}, {:>10}, {pts:>10}, {:>8}, {:>8}, 0x{:08x}",
            p.dts,
            p.duration,
            p.data.size,
            adler32(0, &data)
        )
        .map_err(|e| (2, e.to_string()))?;
    }
    Ok(())
}

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    let (Some(path), Some(which)) = (args.next(), args.next()) else {
        eprintln!("usage: fate_framecrc <file> <all|a|v|s>");
        return ExitCode::from(2);
    };
    match run(&path, &which.to_string_lossy()) {
        Ok(()) => ExitCode::SUCCESS,
        Err((code, message)) => {
            eprintln!("{message}");
            ExitCode::from(code)
        }
    }
}
