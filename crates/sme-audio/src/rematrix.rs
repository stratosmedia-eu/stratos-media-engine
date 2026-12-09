// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2011-2012 Michael Niedermayer (michaelni@gmx.at)
// Copyright (c) Stratos Contributors. Modified: 5.1 to stereo and mono PCM rematrix ports.
// Derived from: ffmpeg/libswresample/rematrix_template.c @ 1041abdc962f
// Derived from: ffmpeg/libswresample/rematrix.c @ 1041abdc962f

//! The 5.1 to stereo downmix rematrix of `libswresample/rematrix_template.c` (`mix6to2`) and `rematrix.c`
//! (`build_matrix`, `auto_matrix`), plus the default speaker layout masks for 1, 2 and 6 channels.

use crate::ac3::decoder::DownmixInfo;

/// `AV_CH_LAYOUT_MONO`.
pub const LAYOUT_MONO: u64 = 0x4;
/// `AV_CH_LAYOUT_STEREO`.
pub const LAYOUT_STEREO: u64 = 0x3;
/// `AV_CH_LAYOUT_5POINT1`: front left and right, front centre, LFE, side left and right (FFmpeg's default for six).
pub const LAYOUT_5POINT1: u64 = 0x60F;
/// `AV_CH_LAYOUT_5POINT1_BACK`: what the AAC encoder takes for six channels.
pub const LAYOUT_5POINT1_BACK: u64 = 0x3F;

/// The default layout FFmpeg gives a channel count (`av_channel_layout_default`), for the counts AC-3 HLS uses.
#[must_use]
pub const fn default_layout(channels: u32) -> Option<u64> {
    match channels {
        1 => Some(LAYOUT_MONO),
        2 => Some(LAYOUT_STEREO),
        6 => Some(LAYOUT_5POINT1),
        _ => None,
    }
}

/// The 5.1 to stereo rematrix of libswresample (`mix6to2` of `rematrix_template.c`, the C path the reference takes
/// for float planes; `build_matrix` of `rematrix.c` for the coefficients), for the one matrix this port serves: Lo/Ro
/// levels from the frame's downmix metadata, the LFE mixed at zero, no normalisation (float output keeps the sum).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Mix6to2 {
    /// Centre mix level (the coefficient of the centre into left and right).
    center: f32,
    /// Surround mix level (the coefficient of each side channel into its own side).
    surround: f32,
}

impl Mix6to2 {
    /// The matrix for a frame's metadata, or `None` where the engine does not reproduce FFmpeg's matrix: Lt/Rt and
    /// Pro Logic II mixes (`matrix_encoding`), and an LFE mix level.
    #[must_use]
    pub fn from_info(info: &DownmixInfo) -> Option<Self> {
        (matches!(info.preferred_downmix, 0 | 2) && !info.lfe_mix_level_exists).then_some(Self {
            center: info.center_mix_level,
            surround: info.surround_mix_level,
        })
    }

    /// Mixes six planes (L R C LFE Ls Rs) into two.
    ///
    /// # Errors
    ///
    /// Returns a static reason when `planes` does not hold six equal-length planes.
    pub fn apply(&self, planes: &[Vec<f32>]) -> Result<Vec<Vec<f32>>, &'static str> {
        let short = "a short decoded frame";
        let [fl, fr, fc, lfe, sl, sr] = planes else {
            return Err("a channel layout other than the requested one");
        };
        let len = fl.len();
        if [fr, fc, lfe, sl, sr].iter().any(|p| p.len() != len) {
            return Err(short);
        }
        let mut left = Vec::with_capacity(len);
        let mut right = Vec::with_capacity(len);
        for i in 0..len {
            let (l, r, c, f, a, b) = (
                *fl.get(i).ok_or(short)?,
                *fr.get(i).ok_or(short)?,
                *fc.get(i).ok_or(short)?,
                *lfe.get(i).ok_or(short)?,
                *sl.get(i).ok_or(short)?,
                *sr.get(i).ok_or(short)?,
            );
            // The LFE coefficient is 0.0 (lfe_mix_level 0 times sqrt(1/2)); the product stays in the sum like FFmpeg's.
            let t = c * self.center + f * 0.0f32;
            left.push(t + l * 1.0f32 + a * self.surround);
            right.push(t + r * 1.0f32 + b * self.surround);
        }
        Ok(vec![left, right])
    }
}

/// The float-to-PCM mono matrix for one, two or six channels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MixToMono {
    coefficients: [f32; 6],
    channels: usize,
}

impl MixToMono {
    /// Builds the normalized matrix for a PCM integer destination. Missing metadata uses the
    /// default centre and surround levels. Layouts or mix metadata outside the port return None.
    pub fn new(layout: u64, downmix: Option<&DownmixInfo>) -> Option<Self> {
        let front = std::f64::consts::FRAC_1_SQRT_2;
        let (channels, mut coefficients) = match layout {
            LAYOUT_MONO => (1, [1.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
            LAYOUT_STEREO => (2, [front, front, 0.0, 0.0, 0.0, 0.0]),
            LAYOUT_5POINT1 | LAYOUT_5POINT1_BACK => {
                let default = std::f32::consts::FRAC_1_SQRT_2;
                let (center, surround) = match downmix {
                    None => (default, default),
                    Some(info) if matches!(info.preferred_downmix, 0 | 2) && !info.lfe_mix_level_exists => {
                        (info.center_mix_level, info.surround_mix_level)
                    }
                    Some(_) => return None,
                };
                let center = f64::from(center) * std::f64::consts::SQRT_2;
                let surround = f64::from(surround) * front;
                (6, [front, front, center, 0.0, surround, surround])
            }
            _ => return None,
        };
        // auto_matrix limits the sum to one when its destination is S16.
        let sum = coefficients.iter().map(|value| value.abs()).sum::<f64>();
        if sum > 1.0 {
            for coefficient in &mut coefficients {
                *coefficient /= sum;
            }
        }
        Some(Self {
            coefficients: coefficients.map(|value| value as f32),
            channels,
        })
    }

    /// Mixes output-rate planes in the native channel order.
    ///
    /// # Errors
    /// The number or lengths of the planes do not match the matrix.
    pub fn apply(&self, planes: &[Vec<f32>]) -> Result<Vec<f32>, &'static str> {
        let count = planes.first().map_or(0, Vec::len);
        if planes.len() != self.channels || planes.iter().any(|plane| plane.len() != count) {
            return Err("invalid mono matrix input planes");
        }
        if let [mono] = planes {
            return Ok(mono.clone());
        }
        if let [left, right] = planes {
            let [l, r, ..] = self.coefficients;
            return Ok(left
                .iter()
                .zip(right)
                .map(|(&left, &right)| l * left + r * right)
                .collect());
        }
        let mut output = vec![0.0; count];
        for (&coefficient, plane) in self
            .coefficients
            .iter()
            .zip(planes)
            .filter(|(coefficient, _)| **coefficient != 0.0)
        {
            for (sample, &value) in output.iter_mut().zip(plane) {
                *sample += coefficient * value;
            }
        }
        Ok(output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(preferred_downmix: u8, lfe_mix_level_exists: bool) -> DownmixInfo {
        DownmixInfo {
            preferred_downmix,
            center_mix_level: 0.5,
            surround_mix_level: 0.25,
            lfe_mix_level_exists,
        }
    }

    #[test]
    fn mix6to2_from_info_serves_only_the_lo_ro_matrix_without_lfe() {
        assert!(Mix6to2::from_info(&info(0, false)).is_some(), "not indicated is Lo/Ro");
        assert!(Mix6to2::from_info(&info(2, false)).is_some());
        assert!(Mix6to2::from_info(&info(1, false)).is_none(), "Lt/Rt changes the signs");
        assert!(Mix6to2::from_info(&info(3, false)).is_none(), "Pro Logic II");
        assert!(Mix6to2::from_info(&info(0, true)).is_none(), "an LFE mix level");
    }

    #[test]
    fn mix6to2_apply_sums_front_centre_and_side_in_ffmpegs_order() {
        let mix = Mix6to2::from_info(&info(2, false)).expect("matrix");
        let planes = vec![vec![1.0f32], vec![-1.0], vec![0.5], vec![9.0], vec![0.25], vec![-0.5]];
        let out = mix.apply(&planes).expect("mixed");
        // left = 0.5*0.5 + 9*0 + 1 + 0.25*0.25; right = 0.25 - 1 - 0.5*0.25
        assert_eq!(out, vec![vec![1.3125f32], vec![-0.875]]);
        assert!(mix.apply(&planes[..5]).is_err(), "five planes are not 5.1");
    }

    #[test]
    fn default_layout_is_ffmpegs_for_one_two_and_six_channels_only() {
        assert_eq!(default_layout(1), Some(0x4));
        assert_eq!(default_layout(2), Some(0x3));
        assert_eq!(default_layout(6), Some(0x60F));
        assert_eq!(default_layout(3), None);
        assert_eq!(default_layout(8), None);
    }
}
