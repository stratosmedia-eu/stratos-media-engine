// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.
//! FATE-01: encodes a 16-bit stereo or mono WAV file with the crate's float AC-3 encoder into a raw AC-3 stream, as the
//! `fate-ac3-encode` case of `tests/fate/ac3.mak` asks FFmpeg to (`-c:a ac3 -b:a 128k`). `scripts/corpus/fate.py` then
//! decodes the stream with the reference build and compares it with the WAV file.
//!
//! Usage: `fate_encode <in.wav> <out.ac3> <bit rate>`
use sme_media::ac3::encoder::{Ac3Encoder, EncoderOptions, Precision, Samples};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

/// Samples per AC-3 frame.
const FRAME: usize = 1536;

fn le16(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes([*b.get(at)?, *b.get(at + 1)?]))
}

fn le32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes([
        *b.get(at)?,
        *b.get(at + 1)?,
        *b.get(at + 2)?,
        *b.get(at + 3)?,
    ]))
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let [_, input, output, bit_rate] = args.as_slice() else {
        return Err("usage: fate_encode <in.wav> <out.ac3> <bit rate>".into());
    };
    let wav = std::fs::read(input)?;
    if wav.get(..4) != Some(b"RIFF") || wav.get(8..12) != Some(b"WAVE") {
        return Err("not a WAV file".into());
    }
    let (mut channels, mut rate, mut data) = (0_usize, 0_u32, None);
    let mut at = 12;
    while let (Some(id), Some(size)) = (wav.get(at..at + 4), le32(&wav, at + 4)) {
        let body = at + 8;
        let end = (body + usize::try_from(size)?).min(wav.len());
        if id == b"fmt " {
            if le16(&wav, body) != Some(1) || le16(&wav, body + 14) != Some(16) {
                return Err("only 16-bit PCM WAV is read".into());
            }
            channels = usize::from(le16(&wav, body + 2).ok_or("short fmt chunk")?);
            rate = le32(&wav, body + 4).ok_or("short fmt chunk")?;
        } else if id == b"data" {
            data = wav.get(body..end);
            break;
        }
        at = end + (end & 1);
    }
    let data = data.ok_or("no data chunk")?;
    let layout = match channels {
        1 => 0x4,
        2 => 0x3,
        other => return Err(format!("{other} channels are not handled here").into()),
    };
    let mut options = EncoderOptions::new(Precision::Float, rate, layout);
    options.bit_rate = bit_rate.parse()?;
    let mut encoder = Ac3Encoder::new(options)?;
    let samples: Vec<i16> = data.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
    let per_channel = samples.len() / channels;
    let planes: Vec<Vec<f32>> = (0..channels)
        .map(|c| {
            (0..per_channel)
                .map(|i| f32::from(samples[i * channels + c]) / 32768.0)
                .collect()
        })
        .collect();
    let mut out = Vec::new();
    for n in 0..per_channel.div_ceil(FRAME) {
        let range = n * FRAME..((n + 1) * FRAME).min(per_channel);
        let slices: Vec<&[f32]> = planes.iter().map(|p| &p[range.clone()]).collect();
        out.extend_from_slice(&encoder.encode_frame(Samples::Float(&slices))?);
    }
    std::fs::write(output, out)?;
    Ok(())
}
