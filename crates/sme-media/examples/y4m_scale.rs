// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.
//! VID-01b: resizes a YUV4MPEG2 file with `video::scale` (the C-path scaler) the way the reference's
//! `-vf scale=W:H -f yuv4mpegpipe` writes it, for `scripts/corpus/compare_video_scale.sh` (byte comparison against the
//! reference run with `-cpuflags 0`) and `scripts/corpus/bench_video_scale.sh` (timing). Not served by `sme`.
//!
//! Usage: `cargo run -q --release -p sme-media --example y4m_scale -- <in.y4m> <out.y4m> <W> <H>`
use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Write};

use sme_media::video::scale::{Yuv420Scaler, yuv420_frame_len};
use sme_media::video::y4m::{FRAME_MARKER, MAX_HEADER, parse_header};

/// The whole run; the error text is printed and exits 1.
fn run(args: &[String]) -> Result<u64, String> {
    let [input, output, w, h] = args else {
        return Err("usage: y4m_scale <in.y4m> <out.y4m> <W> <H>".into());
    };
    let (w, h): (u32, u32) = (
        w.parse().map_err(|_| "bad width".to_owned())?,
        h.parse().map_err(|_| "bad height".to_owned())?,
    );
    let mut reader = BufReader::with_capacity(1 << 20, File::open(input).map_err(|e| e.to_string())?);
    let mut head = Vec::with_capacity(MAX_HEADER);
    // The header ends at the first newline; read byte by byte so the frames stay in the reader.
    let mut byte = [0_u8; 1];
    while head.len() < MAX_HEADER {
        reader.read_exact(&mut byte).map_err(|e| e.to_string())?;
        head.push(byte[0]);
        if byte[0] == b'\n' {
            break;
        }
    }
    let header = parse_header(&head).map_err(|e| e.to_string())?;
    let aspect = header
        .scaled_aspect(w, h)
        .ok_or("a pixel aspect the reference approximates")?;
    let mut scaler = Yuv420Scaler::new(header.width, header.height, w, h).map_err(|e| e.to_string())?;
    let same_size = (w, h) == (header.width, header.height);
    let mut src = vec![0_u8; header.frame_len];
    let mut dst = vec![0_u8; yuv420_frame_len(w, h).ok_or("an output frame too large")?];
    let mut out = BufWriter::with_capacity(1 << 20, File::create(output).map_err(|e| e.to_string())?);
    out.write_all(header.output_line(w, h, aspect).as_bytes())
        .map_err(|e| e.to_string())?;
    let mut marker = [0_u8; 6];
    let mut frames = 0_u64;
    while reader.read_exact(&mut marker).is_ok() {
        reader.read_exact(&mut src).map_err(|e| e.to_string())?;
        out.write_all(FRAME_MARKER).map_err(|e| e.to_string())?;
        if same_size {
            // The reference's scale filter passes a frame of the same size through untouched.
            out.write_all(&src).map_err(|e| e.to_string())?;
        } else {
            scaler.scale(&src, &mut dst).map_err(|e| e.to_string())?;
            out.write_all(&dst).map_err(|e| e.to_string())?;
        }
        frames += 1;
    }
    out.flush().map_err(|e| e.to_string())?;
    Ok(frames)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(frames) => eprintln!("frames={frames}"),
        Err(why) => {
            eprintln!("y4m_scale: {why}");
            std::process::exit(1);
        }
    }
}
