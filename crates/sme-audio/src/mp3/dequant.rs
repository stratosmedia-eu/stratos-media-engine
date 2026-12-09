// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2001, 2002 Fabrice Bellard
// Copyright (c) 2009 Reimar Döffinger <Reimar.Doeffinger@gmx.de>
// Copyright (c) 2020 Andreas Rheinhardt <andreas.rheinhardt@gmail.com>
// Copyright (c) Stratos Contributors. Modified: reproduce the scalar float and escape dequantizer rounding in Rust.
// Derived from: ffmpeg/libavcodec/mpegaudiodec_template.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/mpegaudio_tablegen.h @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/mpegaudiodec_common_tablegen.h @ 1041abdc962f

//! Scalar Layer III magnitude expansion, including integer rounding for Huffman escapes in `mp3float`.

use std::sync::LazyLock;

pub(super) const IMDCT_SCALAR: f64 = 1.759;
const QUARTER_POWERS: [f64; 4] = [
    1.0,
    1.189_207_115_002_721,
    std::f64::consts::SQRT_2,
    1.681_792_830_507_429,
];
const MAX_MAGNITUDE: usize = 15 + (1 << 13) - 1;

static SMALL: LazyLock<[[f32; 15]; 512]> = LazyLock::new(|| {
    let powers: [f64; 15] = std::array::from_fn(|i| (i as f64) * (i as f64).cbrt());
    let mut base = 2.0_f64.powi(-72);
    std::array::from_fn(|exponent| {
        if exponent != 0 && exponent % 4 == 0 {
            base *= 2.0;
        }
        let factor = base * QUARTER_POWERS.get(exponent % 4).copied().unwrap_or_default() / IMDCT_SCALAR;
        powers.map(|p| (p * factor) as f32)
    })
});

static ESCAPES: LazyLock<[[Magnitude; 4]; MAX_MAGNITUDE - 14]> = LazyLock::new(|| {
    std::array::from_fn(|i| {
        let value = (i + 15) as f64;
        let power = value / IMDCT_SCALAR * value.cbrt();
        QUARTER_POWERS.map(|quarter| Magnitude::new(power * quarter))
    })
});

#[derive(Clone, Copy)]
struct Magnitude {
    shift: i32,
    mantissa: u32,
}

impl Magnitude {
    fn new(value: f64) -> Self {
        // `frexp`: the inputs here are finite positive normals. Keep the fractional bits and replace the exponent.
        let bits = value.to_bits();
        let fraction = f64::from_bits((bits & 0x000f_ffff_ffff_ffff) | (1022 << 52));
        let exponent = (bits >> 52) as i32 - 1022;
        Self {
            shift: 103 - exponent,
            mantissa: (fraction * f64::from(1u32 << 31)).round_ties_even() as u32,
        }
    }
}

pub(super) fn expand(coefficient: i16, exponent: i16) -> Option<f32> {
    if coefficient == 0 {
        return Some(0.0);
    }
    let magnitude = usize::from(coefficient.unsigned_abs());
    let exponent = usize::try_from(exponent + 400).ok().filter(|&e| e < 512)?;
    if magnitude < 15 {
        let value = *SMALL.get(exponent)?.get(magnitude)?;
        return Some(if coefficient < 0 { -value } else { value });
    }
    let entry = ESCAPES.get(magnitude - 15)?.get(exponent % 4)?;
    let shift = entry.shift - (exponent / 4) as i32;
    let value = if (0..=31).contains(&shift) {
        let rounding = (1u32 << shift) >> 1;
        (entry.mantissa.wrapping_add(rounding) >> shift) as i32
    } else {
        0
    };
    Some((if coefficient < 0 { value.wrapping_neg() } else { value }) as f32)
}
