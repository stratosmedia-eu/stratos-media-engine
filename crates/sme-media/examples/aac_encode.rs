// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.
//! Encodes interleaved little-endian f32 PCM with the crate's AAC-LC encoder and writes the packets in a
//! small dump format for a spike script, which checks them against the reference build's `framemd5`.
//!
//! Dump format: the extradata (`u32` length, bytes), then per packet `i64` pts, `i64` duration, `u32` length and the
//! bytes, all little-endian.
//!
//! Usage: `cargo run -q -p sme-media --example aac_encode -- <in.f32> <sample rate> <layout mask hex> <bit rate> <out>`
use sme_media::aac_enc::{AacEncoder, FRAME_SIZE};
use std::io::Write;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    let [_, input, rate, mask, bit_rate, output] = args.as_slice() else {
        return Err("usage: aac_encode <in.f32> <sample rate> <layout mask hex> <bit rate> <out>".into());
    };
    let rate: u32 = rate.parse()?;
    let mask = u64::from_str_radix(mask.trim_start_matches("0x"), 16)?;
    let bit_rate: i64 = bit_rate.parse()?;
    let mut enc = AacEncoder::new(rate, mask, bit_rate)?;
    let channels = enc.channels();
    let bytes = std::fs::read(input)?;
    let samples: Vec<f32> = bytes
        .chunks_exact(4)
        .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect();
    let mut out = std::io::BufWriter::new(std::fs::File::create(output)?);
    out.write_all(&u32::try_from(enc.extradata().len())?.to_le_bytes())?;
    out.write_all(enc.extradata())?;
    let mut write = |p: sme_media::aac_enc::AacPacket| -> std::io::Result<()> {
        out.write_all(&p.pts.to_le_bytes())?;
        out.write_all(&p.duration.to_le_bytes())?;
        out.write_all(&(p.data.len() as u32).to_le_bytes())?;
        out.write_all(&p.data)
    };
    for frame in samples.chunks(FRAME_SIZE * channels) {
        let n = frame.len() / channels;
        let planes: Vec<Vec<f32>> = (0..channels)
            .map(|c| (0..n).map(|i| frame[i * channels + c]).collect())
            .collect();
        let refs: Vec<&[f32]> = planes.iter().map(Vec::as_slice).collect();
        if let Some(p) = enc.encode(Some(&refs))? {
            write(p)?;
        }
    }
    while let Some(p) = enc.encode(None)? {
        write(p)?;
    }
    Ok(())
}
