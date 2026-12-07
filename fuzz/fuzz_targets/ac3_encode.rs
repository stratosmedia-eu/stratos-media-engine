// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target for the AC-3 and E-AC-3 encoders (AC3-04, AC3-05): the first bytes of the input choose the layout, sample rate, bit rate,
//! precision and options, the rest is PCM for up to three frames. Nothing may panic, hang or allocate without bound.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_audio::ac3::encoder::{Ac3Encoder, Codec, EncoderOptions, Precision, Samples};

const LAYOUTS: [u64; 12] = [0x4, 0x3, 0x7, 0x103, 0x107, 0x33, 0x603, 0x37, 0x607, 0xB, 0x60F, 0x3F];
const RATES: [u32; 3] = [48000, 44100, 32000];
const BIT_RATES: [u32; 6] = [0, 32_000, 96_000, 192_000, 448_000, 640_000];

fuzz_target!(|data: &[u8]| {
    let Some((head, pcm)) = data.split_at_checked(6) else { return };
    let layout = LAYOUTS[usize::from(head[0]) % LAYOUTS.len()];
    let eac3 = head[1] & 0x80 != 0;
    // E-AC-3 is float only
    let precision = if head[1] & 1 == 0 && !eac3 { Precision::Fixed } else { Precision::Float };
    let mut options = EncoderOptions::new(precision, RATES[usize::from((head[1] >> 1) & 0x3f) % 3], layout);
    options.codec = if eac3 { Codec::Eac3 } else { Codec::Ac3 };
    options.bit_rate = BIT_RATES[usize::from(head[2]) % BIT_RATES.len()];
    options.channel_coupling = i32::from(head[3] % 3) - 1;
    options.cpl_start = i32::from(head[4] % 17) - 1;
    options.stereo_rematrixing = head[5] & 1 == 0;
    options.cutoff = u32::from(head[5] >> 1) * 250;
    let Ok(mut encoder) = Ac3Encoder::new(options) else { return };
    let channels = layout.count_ones() as usize;
    // two bytes per sample, interleaved; short input is repeated so every frame has data
    let samples: Vec<i16> = pcm.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
    if samples.is_empty() {
        return;
    }
    let all = samples.as_slice();
    for frame in 0..3 {
        let plane = move |c: usize| (0..1536).map(move |i| all[(frame * 1536 * channels + i * channels + c) % all.len()]);
        match precision {
            Precision::Fixed => {
                let planes: Vec<Vec<i32>> = (0..channels).map(|c| plane(c).map(|v| i32::from(v) << 16).collect()).collect();
                let refs: Vec<&[i32]> = planes.iter().map(Vec::as_slice).collect();
                let _ = encoder.encode_frame(Samples::Fixed(&refs));
            }
            Precision::Float => {
                let planes: Vec<Vec<f32>> = (0..channels).map(|c| plane(c).map(|v| f32::from(v) / 32768.0).collect()).collect();
                let refs: Vec<&[f32]> = planes.iter().map(Vec::as_slice).collect();
                let _ = encoder.encode_frame(Samples::Float(&refs));
            }
        }
    }
});
