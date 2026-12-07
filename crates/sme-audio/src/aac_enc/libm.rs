// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 1997-2024 Free Software Foundation, Inc.
// Copyright (c) Stratos Contributors. Modified: ported to Rust (the float cube root only), 2026-11-06.
// Derived from: glibc/sysdeps/ieee754/flt-32/s_cbrtf.c @ ef321e23c20e
//! libm functions whose exact bits the reference's output depends on. The reference's AAC encoder calls the system
//! libm (glibc), whose results are not always correctly rounded; Rust's own functions are, so where a result decides a
//! rate-control comparison the encoder uses glibc's algorithm instead.

/// glibc's `cbrtf` (`sysdeps/ieee754/flt-32/s_cbrtf.c`, which x86-64 uses): one Newton step in double precision from a
/// polynomial estimate. It is not correctly rounded (it differs from the exact cube root in about one value in ten
/// of the integers up to 8191), and the escape-codebook cost of `aaccoder.c` calls it, so the bits it returns decide
/// rate-control comparisons; Rust's `f32::cbrt` returns the correctly rounded value and so differs.
pub(crate) fn cbrtf(x: f32) -> f32 {
    const CBRT2: f64 = 1.259_921_049_894_873_2;
    const SQR_CBRT2: f64 = 1.587_401_051_968_199_4;
    const FACTOR: [f64; 5] = [1.0 / SQR_CBRT2, 1.0 / CBRT2, 1.0, CBRT2, SQR_CBRT2];
    let bits = x.abs().to_bits();
    let biased = (bits >> 23) as i32;
    if biased == 0 || biased == 0xff {
        // zero, subnormal, infinity or NaN: not reached by the encoder's escape values (>= 16); the plain root.
        return x.cbrt();
    }
    // frexpf: the mantissa in [0.5, 1) and the exponent
    let xe = biased - 126;
    let xm = f64::from(f32::from_bits((bits & 0x007f_ffff) | (126 << 23)));
    let u = (0.492_659_620_528_969_55 + (0.697_570_460_207_922_8 - 0.191_502_161_678_719_07 * xm) * xm) as f32;
    let t2 = u * u * u;
    let index = usize::try_from(2 + xe % 3).unwrap_or(2);
    let ym = (f64::from(u) * (f64::from(t2) + 2.0 * xm) / (2.0 * f64::from(t2) + xm)
        * FACTOR.get(index).copied().unwrap_or(1.0)) as f32;
    let ym = if x > 0.0 { ym } else { -ym };
    ym * 2f32.powi(xe / 3)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cbrtf_follows_glibc_not_the_correctly_rounded_root() {
        // values from glibc 2.39's cbrtf; the exact roots are 0x40490c61 and 0x4059099a
        assert_eq!(cbrtf(31.0).to_bits(), 0x4049_0c62);
        assert_eq!(cbrtf(39.0).to_bits(), 0x4059_099b);
        assert_eq!(cbrtf(64.0), 4.0);
    }
}
