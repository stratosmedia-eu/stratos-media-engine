// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. Modified: ported to Rust, 2026-10-30.
// Copyright (c) 2005-2012 Michael Niedermayer <michaelni@gmx.at>
// Derived from: ffmpeg/libavcodec/kbdwin.c @ 1041abdc962f
// Derived from: ffmpeg/libavutil/mathematics.c @ 1041abdc962f
//! The Kaiser-Bessel derived window of the AC-3 transform (`ff_kbd_window_init`, `ff_kbd_window_init_fixed`) and the
//! modified Bessel function it needs (`av_bessel_i0`).

/// Longest window FFmpeg builds (`FF_KBD_WINDOW_MAX`).
const KBD_WINDOW_MAX: usize = 1024;

fn eval_poly(coeff: &[f64], x: f64) -> f64 {
    let mut iter = coeff.iter().rev();
    let mut sum = iter.next().copied().unwrap_or(0.0);
    for &c in iter {
        sum *= x;
        sum += c;
    }
    sum
}

/// Modified Bessel function of the first kind of order zero, minimax rational approximations on intervals (Blair and
/// Edwards, Chalk River Report AECL-4928, 1974), `av_bessel_i0`.
pub fn bessel_i0(x: f64) -> f64 {
    const P1: [f64; 15] = [
        -2233558263947437.5,
        -550503696730184.25,
        -32940087627407.75,
        -849251012471.1416,
        -11912746104.985237,
        -103130667.08737981,
        -595456.2601984789,
        -2412.51958760419,
        -7.093534744921055,
        -0.01545397779178685,
        -2.5172644670688976e-05,
        -3.051722645045107e-08,
        -2.6843448573468484e-11,
        -1.5982226675653185e-14,
        -5.24878666279457e-18,
    ];
    const Q1: [f64; 6] = [
        -2233558263947437.5,
        7885869256675.101,
        -12207067397.808979,
        10377081.058062166,
        -4852.7560179962775,
        1.0,
    ];
    const P2: [f64; 7] = [
        -0.00022210262233306573,
        0.013067392038106924,
        -0.4470080572117445,
        5.567451837124076,
        -23.51794567923948,
        31.61132281870113,
        -9.609002196865617,
    ];
    const Q2: [f64; 8] = [
        -0.0005519433023100548,
        0.03254769759481962,
        -1.1151759188741313,
        13.982595353892851,
        -60.22800206674334,
        85.53956325801293,
        -31.44669027513549,
        1.0,
    ];
    if x == 0.0 {
        return 1.0;
    }
    let x = x.abs();
    if x <= 15.0 {
        let y = x * x;
        eval_poly(&P1, y) / eval_poly(&Q1, y)
    } else {
        let y = 1.0 / x - 1.0 / 15.0;
        let r = eval_poly(&P2, y) / eval_poly(&Q2, y);
        let factor = x.exp() / x.sqrt();
        factor * r
    }
}

/// The window in double precision before it is rounded to the sample type: `n` points for the Kaiser-Bessel
/// derived window with parameter `alpha`. Empty for `n` above 1024 or odd.
fn kbd_window(alpha: f32, n: usize) -> Vec<f64> {
    if n == 0 || n > KBD_WINDOW_MAX || n % 2 != 0 {
        return Vec::new();
    }
    let a = f64::from(alpha) * std::f64::consts::PI / n as f64;
    let alpha2 = 4.0 * a * a;
    let half = n / 2;
    let mut temp = Vec::with_capacity(half + 1);
    let mut scale = 0.0;
    for i in 0..=half {
        let tmp = (i * (n - i)) as f64 * alpha2;
        let t = bessel_i0(tmp.sqrt());
        scale += t * f64::from(1 + u8::from(i != 0 && i < half));
        temp.push(t);
    }
    let scale = 1.0 / (scale + 1.0);
    let mut sum = 0.0;
    let mut window = Vec::with_capacity(n);
    for i in 0..n {
        let index = if i <= half { i } else { n - i };
        sum += temp.get(index).copied().unwrap_or(0.0);
        window.push((sum * scale).sqrt());
    }
    window
}

/// The float window (`ff_kbd_window_init`).
pub fn window_float(alpha: f32, n: usize) -> Vec<f32> {
    kbd_window(alpha, n).into_iter().map(|v| v as f32).collect()
}

/// The 31-bit fixed-point window, `lrint(2147483647 * w)` (`ff_kbd_window_init_fixed`).
pub fn window_fixed(alpha: f32, n: usize) -> Vec<i32> {
    kbd_window(alpha, n)
        .into_iter()
        .map(|v| (2_147_483_647.0 * v).round_ties_even() as i32)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bessel_matches_known_values() {
        assert_eq!(bessel_i0(0.0), 1.0);
        assert!((bessel_i0(1.0) - 1.266_065_877_752_008_4).abs() < 1e-13);
        assert!((bessel_i0(5.0) - 27.239_871_823_604_442).abs() < 1e-10);
        assert!((bessel_i0(20.0) - 4.355_828_255_955_353e7).abs() / 4.355_828_255_955_353e7 < 1e-12);
        assert_eq!(bessel_i0(-3.0), bessel_i0(3.0));
    }

    #[test]
    fn ac3_window_is_power_complementary_and_rises() {
        let w = window_float(5.0, 256);
        assert_eq!(w.len(), 256);
        // Princen-Bradley for the rising window of the overlap: w[i]^2 + w[255 - i]^2 = 1
        for i in 0..128 {
            let sum = f64::from(w[i]).powi(2) + f64::from(w[255 - i]).powi(2);
            assert!((sum - 1.0).abs() < 1e-6, "i {i}: {sum}");
        }
        assert!(w.windows(2).all(|p| p[0] <= p[1]), "rises from 0 to 1");
        assert!(w[0] < 0.001 && w[255] > 0.999);
    }

    #[test]
    fn fixed_window_is_the_scaled_float_window() {
        let f = window_float(5.0, 256);
        let x = window_fixed(5.0, 256);
        for (a, b) in f.iter().zip(&x) {
            assert!((f64::from(*a) * 2_147_483_647.0 - f64::from(*b)).abs() < 200.0);
        }
    }

    #[test]
    fn unsupported_sizes_give_an_empty_window() {
        assert!(window_float(5.0, 0).is_empty());
        assert!(window_float(5.0, 7).is_empty());
        assert!(window_float(5.0, 2048).is_empty());
    }
}
