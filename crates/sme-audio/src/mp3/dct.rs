// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2001, 2002 Fabrice Bellard
// Copyright (c) Stratos Contributors. Modified: perform the scalar butterflies on safe Rust arrays.
// Derived from: ffmpeg/libavcodec/dct32_template.c @ 1041abdc962f

//! The scalar DCT32 factored into butterfly passes.

// Reciprocal of twice the cosine at each butterfly. The reference's power-of-two multipliers are exact.
const COS0: [f32; 16] = [
    f32::from_bits(0x3f00_2785),
    f32::from_bits(0x3f01_668b),
    f32::from_bits(0x3f03_f45b),
    f32::from_bits(0x3f07_f268),
    f32::from_bits(0x3f0d_9838),
    f32::from_bits(0x3f15_3b3a),
    f32::from_bits(0x3f1f_5c6e),
    f32::from_bits(0x3f2c_c03d),
    f32::from_bits(0x3f3e_99ee),
    f32::from_bits(0x3f56_df9e),
    f32::from_bits(0x3f78_fa3b),
    f32::from_bits(0x3f95_b035),
    f32::from_bits(0x3fbd_f91b),
    f32::from_bits(0x4003_b2af),
    f32::from_bits(0x405a_1642),
    f32::from_bits(0x4123_0a46),
];
const COS1: [f32; 8] = [
    f32::from_bits(0x3f00_9e8d),
    f32::from_bits(0x3f05_c278),
    f32::from_bits(0x3f11_233f),
    f32::from_bits(0x3f25_961d),
    f32::from_bits(0x3f49_c480),
    f32::from_bits(0x3f87_c449),
    f32::from_bits(0x3fdc_7926),
    f32::from_bits(0x40a3_3c9c),
];
const COS2: [f32; 4] = [
    f32::from_bits(0x3f02_81f7),
    f32::from_bits(0x3f19_f1bd),
    f32::from_bits(0x3f66_64d7),
    f32::from_bits(0x4024_06cf),
];
const COS3: [f32; 2] = [f32::from_bits(0x3f0a_8bd4), f32::from_bits(0x3fa7_3d75)];

fn butterflies(samples: &mut [f32], coefficients: &[f32], negate: bool) {
    let (low, high) = samples.split_at_mut(coefficients.len());
    for ((a, b), &c) in low.iter_mut().zip(high.iter_mut().rev()).zip(coefficients) {
        let sum = *a + *b;
        let difference = *a - *b;
        *a = sum;
        *b = (if negate { -c } else { c }) * difference;
    }
}

pub(super) fn transform(mut x: [f32; 32]) -> Option<[f32; 32]> {
    butterflies(&mut x, &COS0, false);
    for (coefficients, size) in [(&COS1[..], 16), (&COS2, 8), (&COS3, 4)] {
        for (index, group) in x.chunks_exact_mut(size).enumerate() {
            butterflies(group, coefficients, index % 2 != 0);
        }
    }

    let cosine = std::f32::consts::FRAC_1_SQRT_2;
    for block in x.chunks_exact_mut(8) {
        let [a, b, c, d, e, f, g, h] = block else { return None };
        (*a, *b, *c, *d) = (*a + *b, cosine * (*a - *b), *c + *d, -cosine * (*c - *d));
        *c += *d;
        (*e, *f, *g, *h) = (*e + *f, cosine * (*e - *f), *g + *h, -cosine * (*g - *h));
        *g += *h;
        *e += *g;
        *g += *f;
        *f += *h;
    }

    x[8] += x[12];
    x[12] += x[10];
    x[10] += x[14];
    x[14] += x[9];
    x[9] += x[13];
    x[13] += x[11];
    x[11] += x[15];
    x[24] += x[28];
    x[28] += x[26];
    x[26] += x[30];
    x[30] += x[25];
    x[25] += x[29];
    x[29] += x[27];
    x[27] += x[31];

    Some([
        x[0],
        x[16] + x[24],
        x[8],
        x[24] + x[20],
        x[4],
        x[20] + x[28],
        x[12],
        x[28] + x[18],
        x[2],
        x[18] + x[26],
        x[10],
        x[26] + x[22],
        x[6],
        x[22] + x[30],
        x[14],
        x[30] + x[17],
        x[1],
        x[17] + x[25],
        x[9],
        x[25] + x[21],
        x[5],
        x[21] + x[29],
        x[13],
        x[29] + x[19],
        x[3],
        x[19] + x[27],
        x[11],
        x[27] + x[23],
        x[7],
        x[23] + x[31],
        x[15],
        x[31],
    ])
}
