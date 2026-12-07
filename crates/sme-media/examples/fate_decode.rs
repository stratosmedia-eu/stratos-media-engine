// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.
//! FATE-01: decodes a raw AC-3, E-AC-3 or DTS stream (or a `.dtshd` file's core) with the crate's own decoders and
//! writes interleaved PCM, as the FATE cases of `tests/fate/ac3.mak` and `dca.mak` ask FFmpeg to do
//! (`-f s16le`/`f32le -af aresample`). `scripts/corpus/fate.py` runs it and compares the output with the fate-suite file.
//!
//! Usage: `fate_decode <ac3|ac3_fixed|dts> <in> <out> <s16le|f32le> [mono|stereo]`
//!
//! Float samples become 16-bit the way libswresample does without dither: `lrintf(x * 32768)` clamped.
use sme_media::ac3::decoder::{Ac3Decoder, DecoderOptions, Downmix, Pcm, Precision};
use sme_media::dca::DcaDecoder;
use std::io::Write;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

/// The planes of one decoded frame.
enum Planes {
    Float(Vec<Vec<f32>>),
    Short(Vec<Vec<i16>>),
}

fn to_s16(x: f32) -> i16 {
    // The clamp keeps the value inside i16, so the cast cannot truncate.
    (x * 32768.0).round_ties_even().clamp(-32768.0, 32767.0) as i16
}

fn write_planes(out: &mut impl Write, planes: &Planes, format: &str) -> Result<()> {
    let (channels, samples) = match planes {
        Planes::Float(p) => (p.len(), p.first().map_or(0, Vec::len)),
        Planes::Short(p) => (p.len(), p.first().map_or(0, Vec::len)),
    };
    let mut buf = Vec::with_capacity(samples * channels * 4);
    for i in 0..samples {
        for c in 0..channels {
            match (planes, format) {
                (Planes::Float(p), "s16le") => buf.extend_from_slice(&to_s16(p[c][i]).to_le_bytes()),
                (Planes::Float(p), "f32le") => buf.extend_from_slice(&p[c][i].to_le_bytes()),
                (Planes::Short(p), "s16le") => buf.extend_from_slice(&p[c][i].to_le_bytes()),
                _ => return Err(format!("format {format} is not available for this decoder").into()),
            }
        }
    }
    out.write_all(&buf)?;
    Ok(())
}

/// The core frames of a DTS file (`7FFE8001`, big-endian 16-bit words). Two rules follow what the reference does with a
/// `.dtshd` file, measured on the fate-suite's `dcadec-suite`: a frame is complete only once the next sync word follows
/// it (the reference's output has no sample of the last frame), and an extension sub-stream (`64582025`, DTS-HD) between
/// two core frames is an error, as `sme` sends such streams to the fallback.
fn dts_frames(data: &[u8]) -> Result<Vec<&[u8]>> {
    const SYNC: [u8; 4] = [0x7f, 0xfe, 0x80, 0x01];
    const EXSS: [u8; 4] = [0x64, 0x58, 0x20, 0x25];
    let find = |from: usize, word: &[u8; 4]| data.get(from..).and_then(|r| r.windows(4).position(|w| w == word));
    let mut frames = Vec::new();
    let Some(mut at) = find(0, &SYNC) else {
        return Err("no DTS core frame".into());
    };
    while let Some(header) = data.get(at..at + 8) {
        let size =
            ((usize::from(header[5] & 3) << 12) | (usize::from(header[6]) << 4) | usize::from(header[7] >> 4)) + 1;
        let end = (at + size).min(data.len());
        let Some(skip) = find(end, &SYNC) else {
            break;
        };
        if find(end, &EXSS).is_some_and(|x| x < skip) {
            return Err("a DTS-HD extension sub-stream follows the core".into());
        }
        frames.push(&data[at..end]);
        at = end + skip;
    }
    Ok(frames)
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let [_, codec, input, output, format, rest @ ..] = args.as_slice() else {
        return Err("usage: fate_decode <ac3|ac3_fixed|dts> <in> <out> <s16le|f32le> [mono|stereo]".into());
    };
    let data = std::fs::read(input)?;
    let mut out = std::io::BufWriter::new(std::fs::File::create(output)?);
    match codec.as_str() {
        "ac3" | "ac3_fixed" => {
            let downmix = match rest.first().map(String::as_str) {
                None => None,
                Some("mono") => Some(Downmix::Mono),
                Some("stereo") => Some(Downmix::Stereo),
                Some(other) => return Err(format!("unknown downmix {other}").into()),
            };
            let precision = if codec == "ac3_fixed" {
                Precision::Fixed
            } else {
                Precision::Float
            };
            let mut decoder = Ac3Decoder::new(DecoderOptions {
                precision,
                downmix,
                ..DecoderOptions::default()
            })?;
            let mut at = 0;
            while at < data.len() {
                let decoded = decoder.decode(&data[at..])?;
                if decoded.consumed == 0 {
                    return Err("decoder consumed nothing".into());
                }
                at += decoded.consumed;
                if let Some(frame) = decoded.frame {
                    let planes = match frame.pcm {
                        Pcm::Float(p) => Planes::Float(p),
                        Pcm::Fixed(p) => Planes::Short(p),
                    };
                    write_planes(&mut out, &planes, format)?;
                }
            }
        }
        "dts" => {
            let mut decoder = DcaDecoder::new()?;
            for frame in dts_frames(&data)? {
                let decoded = decoder.decode(frame)?;
                write_planes(&mut out, &Planes::Float(decoded.planes), format)?;
            }
        }
        other => return Err(format!("unknown codec {other}").into()),
    }
    out.flush()?;
    Ok(())
}
