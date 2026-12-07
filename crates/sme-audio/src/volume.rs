// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Linear audio gain for `-af volume=<n>` (`af_volume.c` at its default `precision=float`, `vector_fmul_scalar_c` of
//! `libavutil/float_dsp.c`).

/// A volume gain: finite and above zero (`PartialEq` is total on such values).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Gain(f32);

impl Eq for Gain {}

impl Gain {
    /// The single-precision gain for the double `af_volume.c` evaluated (`vector_fmul_scalar` takes a `float`), or `None`
    /// for a value that is not finite and above zero.
    #[must_use]
    pub fn new(volume: f64) -> Option<Self> {
        let gain = volume as f32;
        (gain.is_finite() && gain > 0.0).then_some(Self(gain))
    }

    /// The gain.
    #[must_use]
    pub const fn get(self) -> f32 {
        self.0
    }

    /// Multiplies each float sample of every plane by the gain (`vector_fmul_scalar_c`: `dst[i] = src[i] * mul`).
    #[must_use]
    pub fn apply(self, planes: &[Vec<f32>]) -> Vec<Vec<f32>> {
        planes
            .iter()
            .map(|plane| plane.iter().map(|&sample| sample * self.0).collect())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gain_is_the_single_precision_value_of_the_double() {
        assert_eq!(Gain::new(2.0).map(Gain::get), Some(2.0));
        assert_eq!(Gain::new(1.5).map(Gain::get), Some(1.5));
        // `(float)0.7`: the double rounded once to single precision.
        assert_eq!(Gain::new(0.7).map(Gain::get), Some(0.7f32));
        for bad in [0.0, -1.0, f64::NAN, f64::INFINITY, 1e300] {
            assert_eq!(Gain::new(bad), None, "{bad}");
        }
        let planes = vec![vec![0.25_f32, -0.5_f32]];
        assert_eq!(
            Gain::new(2.0).expect("gain").apply(&planes),
            vec![vec![0.5_f32, -1.0_f32]]
        );
    }
}
