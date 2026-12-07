// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2000 Fabrice Bellard
// Copyright (c) 2000, 2001, 2002 Fabrice Bellard
// Copyright (c) Stratos Contributors. Modified: ported to Rust, bounds-checked slices, 2026-10-30.
// Derived from: ffmpeg/libavcodec/ac3.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/ac3.h @ 1041abdc962f
//! AC-3 bit allocation shared by the decoder and the encoder (ATSC A/52 section 7.2.2): the power spectral density of
//! the exponents and the masking curve. All arithmetic is integer and bit exact with FFmpeg's; the arrays hold
//! `i16` like the C `int16_t`, so sums are stored back with the same truncation.

use super::Ac3Error;
use super::bit_alloc_tab::{HEARING_THRESHOLD_TAB, LOG_ADD_TAB};
use super::defs::{AC3_CRITICAL_BANDS, DeltaStrategy};
use super::tab::{BAND_START_TAB, BIN_TO_BAND_TAB};
use std::ops::Range;

/// Highest coefficient bin plus one the bit allocation covers (the last entry of `BAND_START_TAB`).
const MAX_BIN: usize = 253;
/// Most delta bit allocation segments the syntax allows.
const MAX_DBA_SEGMENTS: usize = 8;

/// Adjustable bit allocation parameters (`AC3BitAllocParameters`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BitAllocParameters {
    /// Sample rate code (0 = 48 kHz, 1 = 44.1 kHz, 2 = 32 kHz).
    pub sr_code: usize,
    /// Shift applied to the band number for the hearing threshold (the bit stream id offset, 0..=2).
    pub sr_shift: usize,
    /// Slow gain.
    pub slow_gain: i32,
    /// Slow decay.
    pub slow_decay: i32,
    /// Fast decay.
    pub fast_decay: i32,
    /// Decibels per bit.
    pub db_per_bit: i32,
    /// Noise floor.
    pub floor: i32,
    /// Coupling fast leak initial value.
    pub cpl_fast_leak: i32,
    /// Coupling slow leak initial value.
    pub cpl_slow_leak: i32,
}

/// Delta bit allocation segments for [`calc_mask`] (`dba_mode`, `dba_nsegs`, `dba_offsets`, `dba_lengths`,
/// `dba_values`).
#[derive(Debug, Clone, Copy)]
pub struct DeltaAllocation<'a> {
    /// Reuse, new or none; only reuse and new apply the segments.
    pub mode: DeltaStrategy,
    /// Number of segments.
    pub segments: usize,
    /// Band offset of each segment from the end of the previous one.
    pub offsets: &'a [u8],
    /// Length of each segment in bands.
    pub lengths: &'a [u8],
    /// Delta code of each segment.
    pub values: &'a [u8],
}

const BAD_RANGE: Ac3Error = Ac3Error::new("bin range outside the bit allocation tables");
const SHORT_BUFFER: Ac3Error = Ac3Error::new("buffer shorter than the bin range");
const BAD_TABLE_INDEX: Ac3Error = Ac3Error::new("bit allocation table index out of range");
const BAD_DELTA: Ac3Error = Ac3Error::new("invalid delta bit allocation segments");

fn band_start(band: usize) -> Result<usize, Ac3Error> {
    BAND_START_TAB.get(band).map(|&v| usize::from(v)).ok_or(BAD_TABLE_INDEX)
}

fn bin_to_band(bin: usize) -> Result<usize, Ac3Error> {
    BIN_TO_BAND_TAB.get(bin).map(|&v| usize::from(v)).ok_or(BAD_TABLE_INDEX)
}

fn at(values: &[i16], index: usize) -> Result<i32, Ac3Error> {
    values.get(index).map(|&v| i32::from(v)).ok_or(SHORT_BUFFER)
}

fn calc_lowcomp1(a: i32, b0: i32, b1: i32, c: i32) -> i32 {
    if b0 + 256 == b1 {
        c
    } else if b0 > b1 {
        (a - 64).max(0)
    } else {
        a
    }
}

fn calc_lowcomp(a: i32, b0: i32, b1: i32, bin: usize) -> i32 {
    if bin < 7 {
        calc_lowcomp1(a, b0, b1, 384)
    } else if bin < 20 {
        calc_lowcomp1(a, b0, b1, 320)
    } else {
        (a - 128).max(0)
    }
}

/// Calculates the log power spectral density of the exponents `exp` over the bins `start..end` into `psd`
/// (128 units are -6 dB) and the power of each critical band into `band_psd` (`ff_ac3_bit_alloc_calc_psd`).
///
/// # Errors
/// If `start >= end`, `end` is above 253 or a buffer is too short (`exp` and `psd` need `end` entries, `band_psd`
/// the 50 critical bands).
pub fn calc_psd(exp: &[i8], start: usize, end: usize, psd: &mut [i16], band_psd: &mut [i16]) -> Result<(), Ac3Error> {
    if start >= end || end > MAX_BIN {
        return Err(BAD_RANGE);
    }
    if exp.len() < end || psd.len() < end || band_psd.len() < AC3_CRITICAL_BANDS {
        return Err(SHORT_BUFFER);
    }
    // exponent mapping to PSD
    for (p, &e) in psd.iter_mut().zip(exp.iter()).take(end).skip(start) {
        *p = 3072 - i16::from(e) * 128;
    }

    // PSD integration
    let mut bin = start;
    let mut band = bin_to_band(start)?;
    loop {
        let mut v = at(psd, bin)?;
        bin += 1;
        let band_end = band_start(band + 1)?.min(end);
        while bin < band_end {
            let p = at(psd, bin)?;
            let max = v.max(p);
            // logadd
            let adr = usize::try_from((max - ((v + p + 1) >> 1)).min(255)).map_err(|_| BAD_TABLE_INDEX)?;
            let add = LOG_ADD_TAB.get(adr).copied().ok_or(BAD_TABLE_INDEX)?;
            v = max + i32::from(add);
            bin += 1;
        }
        // v is a log-power sum of values in -13184..=19456 plus at most 64 per step: it fits i16 like the C store.
        *band_psd.get_mut(band).ok_or(SHORT_BUFFER)? = v as i16;
        band += 1;
        if end <= band_start(band)? {
            return Ok(());
        }
    }
}

/// Calculates the masking curve `mask` over the bands of the bins `bins` from the band power `band_psd`
/// (`ff_ac3_bit_alloc_calc_mask`): the excitation from `s`, compared with the hearing threshold, adjusted by the delta
/// bit allocation `dba` when it is new or reused. `is_lfe` selects the LFE special case.
///
/// # Errors
/// If `end` is 0 or above 253, a buffer has fewer than 50 entries, a table index is out of range, or the delta
/// segments do not fit (more than 8, or past band 50).
pub fn calc_mask(
    s: &BitAllocParameters,
    band_psd: &[i16],
    bins: Range<usize>,
    fast_gain: i32,
    is_lfe: bool,
    dba: &DeltaAllocation<'_>,
    mask: &mut [i16],
) -> Result<(), Ac3Error> {
    let Range { start, end } = bins;
    if end == 0 || start >= end || end > MAX_BIN {
        return Err(BAD_RANGE);
    }
    if band_psd.len() < AC3_CRITICAL_BANDS || mask.len() < AC3_CRITICAL_BANDS {
        return Err(SHORT_BUFFER);
    }
    let mut excite = [0_i16; AC3_CRITICAL_BANDS];
    let (mut fastleak, mut slowleak) = (0_i32, 0_i32);

    // excitation function
    let band_start = bin_to_band(start)?;
    let band_end = bin_to_band(end - 1)? + 1;
    let begin;

    if band_start == 0 {
        let mut lowcomp = calc_lowcomp1(0, at(band_psd, 0)?, at(band_psd, 1)?, 384);
        *excite.get_mut(0).ok_or(BAD_TABLE_INDEX)? = (at(band_psd, 0)? - fast_gain - lowcomp) as i16;
        lowcomp = calc_lowcomp1(lowcomp, at(band_psd, 1)?, at(band_psd, 2)?, 384);
        *excite.get_mut(1).ok_or(BAD_TABLE_INDEX)? = (at(band_psd, 1)? - fast_gain - lowcomp) as i16;
        let mut first = 7;
        for band in 2..7 {
            if !(is_lfe && band == 6) {
                lowcomp = calc_lowcomp1(lowcomp, at(band_psd, band)?, at(band_psd, band + 1)?, 384);
            }
            fastleak = at(band_psd, band)? - fast_gain;
            slowleak = at(band_psd, band)? - s.slow_gain;
            *excite.get_mut(band).ok_or(BAD_TABLE_INDEX)? = (fastleak - lowcomp) as i16;
            if !(is_lfe && band == 6) && at(band_psd, band)? <= at(band_psd, band + 1)? {
                first = band + 1;
                break;
            }
        }

        let end1 = band_end.min(22);
        for band in first..end1 {
            if !(is_lfe && band == 6) {
                lowcomp = calc_lowcomp(lowcomp, at(band_psd, band)?, at(band_psd, band + 1)?, band);
            }
            fastleak = (fastleak - s.fast_decay).max(at(band_psd, band)? - fast_gain);
            slowleak = (slowleak - s.slow_decay).max(at(band_psd, band)? - s.slow_gain);
            *excite.get_mut(band).ok_or(BAD_TABLE_INDEX)? = (fastleak - lowcomp).max(slowleak) as i16;
        }
        begin = 22;
    } else {
        // coupling channel
        begin = band_start;
        fastleak = (s.cpl_fast_leak << 8) + 768;
        slowleak = (s.cpl_slow_leak << 8) + 768;
    }

    for band in begin..band_end {
        fastleak = (fastleak - s.fast_decay).max(at(band_psd, band)? - fast_gain);
        slowleak = (slowleak - s.slow_decay).max(at(band_psd, band)? - s.slow_gain);
        *excite.get_mut(band).ok_or(BAD_TABLE_INDEX)? = fastleak.max(slowleak) as i16;
    }

    // compute masking curve
    for band in band_start..band_end {
        let tmp = s.db_per_bit - at(band_psd, band)?;
        let e = excite.get_mut(band).ok_or(BAD_TABLE_INDEX)?;
        if tmp > 0 {
            *e = (i32::from(*e) + (tmp >> 2)) as i16;
        }
        let threshold = HEARING_THRESHOLD_TAB
            .get(
                band.checked_shr(u32::try_from(s.sr_shift).map_err(|_| BAD_TABLE_INDEX)?)
                    .ok_or(BAD_TABLE_INDEX)?,
            )
            .and_then(|row| row.get(s.sr_code))
            .copied()
            .ok_or(BAD_TABLE_INDEX)?;
        *mask.get_mut(band).ok_or(BAD_TABLE_INDEX)? = i32::from(threshold).max(i32::from(*e)) as i16;
    }

    // delta bit allocation
    if matches!(dba.mode, DeltaStrategy::Reuse | DeltaStrategy::New) {
        if dba.segments > MAX_DBA_SEGMENTS {
            return Err(BAD_DELTA);
        }
        let mut band = band_start;
        for seg in 0..dba.segments {
            band += usize::from(*dba.offsets.get(seg).ok_or(BAD_DELTA)?);
            let length = usize::from(*dba.lengths.get(seg).ok_or(BAD_DELTA)?);
            if band >= AC3_CRITICAL_BANDS || length > AC3_CRITICAL_BANDS - band {
                return Err(BAD_DELTA);
            }
            let value = i32::from(*dba.values.get(seg).ok_or(BAD_DELTA)?);
            let delta = if value >= 4 {
                (value - 3) * 128
            } else {
                (value - 4) * 128
            };
            for _ in 0..length {
                let m = mask.get_mut(band).ok_or(BAD_DELTA)?;
                *m = (i32::from(*m) + delta) as i16;
                band += 1;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params() -> BitAllocParameters {
        // 48 kHz, slow gain 0x540, slow decay 0x0f, fast decay 0x3f, 0 dB per bit, floor 0x2f0: bsid 8, code 0.
        BitAllocParameters {
            sr_code: 0,
            sr_shift: 0,
            slow_gain: 0x540,
            slow_decay: 0x0f,
            fast_decay: 0x3f,
            db_per_bit: 0x000,
            floor: 0x2f0,
            cpl_fast_leak: 0,
            cpl_slow_leak: 0,
        }
    }

    const NO_DELTA: DeltaAllocation<'static> = DeltaAllocation {
        mode: DeltaStrategy::None,
        segments: 0,
        offsets: &[],
        lengths: &[],
        values: &[],
    };

    #[test]
    fn psd_of_flat_exponents_follows_the_log_add_table_by_hand() {
        let exp = [0_i8; 253];
        let (mut psd, mut band_psd) = ([0_i16; 256], [0_i16; 50]);
        calc_psd(&exp, 0, 253, &mut psd, &mut band_psd).unwrap();
        assert!(psd[..253].iter().all(|&p| p == 3072));
        // one bin per band up to band 27: the band power is the bin power
        assert!(band_psd[..28].iter().all(|&p| p == 3072));
        // band 28 has 3 bins (28, 29, 30): 3072, then +0x40 (equal values, adr 0), then adr 32 = (3136 - 3104):
        // LOG_ADD_TAB[32] is 0x25
        assert_eq!(band_psd[28], 3072 + 0x40 + 0x25);
        // band 49 has 24 bins; every added bin adds less than the one before
        assert!(band_psd[49] > band_psd[28]);
    }

    #[test]
    fn psd_integration_stops_at_the_end_bin() {
        let exp = [3_i8; 253];
        let (mut psd, mut band_psd) = ([0_i16; 256], [0_i16; 50]);
        calc_psd(&exp, 0, 30, &mut psd, &mut band_psd).unwrap();
        assert_eq!(psd[29], 3072 - 3 * 128);
        assert_eq!(psd[30], 0, "bins at and after `end` are untouched");
        // bins 28 and 29 only (the band starts at 28 and the range ends at 30): one logadd of equal values
        assert_eq!(band_psd[28], 3072 - 3 * 128 + 0x40);
        assert_eq!(band_psd[29], 0, "bands past the end are untouched");
    }

    #[test]
    fn psd_refuses_ranges_and_buffers_that_do_not_fit() {
        let (mut psd, mut band_psd) = ([0_i16; 256], [0_i16; 50]);
        let exp = [0_i8; 253];
        assert!(calc_psd(&exp, 5, 5, &mut psd, &mut band_psd).is_err());
        assert!(calc_psd(&exp, 0, 254, &mut psd, &mut band_psd).is_err());
        assert!(calc_psd(&exp[..10], 0, 11, &mut psd, &mut band_psd).is_err());
        assert!(calc_psd(&exp, 0, 20, &mut psd, &mut band_psd[..49]).is_err());
    }

    #[test]
    fn mask_never_falls_below_the_hearing_threshold() {
        let exp = [10_i8; 253];
        let (mut psd, mut band_psd, mut mask) = ([0_i16; 256], [0_i16; 50], [0_i16; 50]);
        calc_psd(&exp, 0, 253, &mut psd, &mut band_psd).unwrap();
        calc_mask(&params(), &band_psd, 0..253, 0x080, false, &NO_DELTA, &mut mask).unwrap();
        for (band, &m) in mask.iter().enumerate() {
            let threshold = crate::ac3::bit_alloc_tab::HEARING_THRESHOLD_TAB[band][0] as i16;
            assert!(m >= threshold, "band {band}: {m} < {threshold}");
        }
    }

    #[test]
    fn loud_low_bands_raise_the_mask_of_their_neighbours() {
        let mut band_psd = [1000_i16; 50];
        band_psd[3] = 3000;
        let mut mask_loud = [0_i16; 50];
        let mut mask_quiet = [0_i16; 50];
        calc_mask(&params(), &band_psd, 0..253, 0x080, false, &NO_DELTA, &mut mask_loud).unwrap();
        calc_mask(
            &params(),
            &[1000_i16; 50],
            0..253,
            0x080,
            false,
            &NO_DELTA,
            &mut mask_quiet,
        )
        .unwrap();
        assert!(mask_loud[4] > mask_quiet[4] && mask_loud[10] > mask_quiet[10]);
    }

    #[test]
    fn coupling_channel_starts_from_the_leak_values() {
        // a coupling channel starts at a band above 0: the leaks seed the excitation instead of the LFE-aware prologue
        let band_psd = [2000_i16; 50];
        let mut mask = [0_i16; 50];
        let mut p = params();
        p.cpl_fast_leak = 4;
        p.cpl_slow_leak = 4;
        calc_mask(&p, &band_psd, 37..253, 0x080, false, &NO_DELTA, &mut mask).unwrap();
        let band_start = usize::from(BIN_TO_BAND_TAB[37]);
        // fastleak = (4 << 8) + 768 = 1792; max(1792 - 63, 2000 - 128) = 1872
        assert_eq!(i32::from(mask[band_start]), 1872);
    }

    #[test]
    fn delta_allocation_adds_to_the_selected_bands() {
        let band_psd = [2000_i16; 50];
        let (mut base, mut with_delta) = ([0_i16; 50], [0_i16; 50]);
        calc_mask(&params(), &band_psd, 0..253, 0x080, false, &NO_DELTA, &mut base).unwrap();
        // two segments: bands 2..4 get code 5 (+2 * 128), bands 6..7 get code 1 (-3 * 128)
        let delta = DeltaAllocation {
            mode: DeltaStrategy::New,
            segments: 2,
            offsets: &[2, 2],
            lengths: &[2, 1],
            values: &[5, 1],
        };
        calc_mask(&params(), &band_psd, 0..253, 0x080, false, &delta, &mut with_delta).unwrap();
        for band in 0..50 {
            let expected = match band {
                2 | 3 => 256,
                6 => -384,
                _ => 0,
            };
            assert_eq!(
                i32::from(with_delta[band]) - i32::from(base[band]),
                expected,
                "band {band}"
            );
        }
        // reuse applies the segments as well, none and reserved do not
        let mut reused = [0_i16; 50];
        calc_mask(
            &params(),
            &band_psd,
            0..253,
            0x080,
            false,
            &DeltaAllocation {
                mode: DeltaStrategy::Reuse,
                ..delta
            },
            &mut reused,
        )
        .unwrap();
        assert_eq!(reused, with_delta);
        let mut ignored = [0_i16; 50];
        calc_mask(
            &params(),
            &band_psd,
            0..253,
            0x080,
            false,
            &DeltaAllocation {
                mode: DeltaStrategy::Reserved,
                ..delta
            },
            &mut ignored,
        )
        .unwrap();
        assert_eq!(ignored, base);
    }

    #[test]
    fn delta_allocation_refuses_segments_that_do_not_fit() {
        let band_psd = [2000_i16; 50];
        let mut mask = [0_i16; 50];
        let bad = |segments, offsets: &'static [u8], lengths: &'static [u8], values: &'static [u8]| DeltaAllocation {
            mode: DeltaStrategy::New,
            segments,
            offsets,
            lengths,
            values,
        };
        // more than 8 segments
        assert!(
            calc_mask(
                &params(),
                &band_psd,
                0..253,
                0x80,
                false,
                &bad(9, &[1; 9], &[1; 9], &[4; 9]),
                &mut mask
            )
            .is_err()
        );
        // runs past band 50
        assert!(
            calc_mask(
                &params(),
                &band_psd,
                0..253,
                0x80,
                false,
                &bad(1, &[49], &[2], &[4]),
                &mut mask
            )
            .is_err()
        );
        // starts at band 50
        assert!(
            calc_mask(
                &params(),
                &band_psd,
                0..253,
                0x80,
                false,
                &bad(1, &[50], &[0], &[4]),
                &mut mask
            )
            .is_err()
        );
        // arrays shorter than the segment count
        assert!(
            calc_mask(
                &params(),
                &band_psd,
                0..253,
                0x80,
                false,
                &bad(2, &[1], &[1, 1], &[4, 4]),
                &mut mask
            )
            .is_err()
        );
    }

    #[test]
    fn mask_refuses_ranges_and_buffers_that_do_not_fit() {
        let band_psd = [2000_i16; 50];
        let mut mask = [0_i16; 50];
        assert!(calc_mask(&params(), &band_psd, 0..0, 0, false, &NO_DELTA, &mut mask).is_err());
        assert!(calc_mask(&params(), &band_psd, 0..254, 0, false, &NO_DELTA, &mut mask).is_err());
        assert!(calc_mask(&params(), &band_psd[..49], 0..253, 0, false, &NO_DELTA, &mut mask).is_err());
        let mut bad = params();
        bad.sr_code = 3;
        assert!(calc_mask(&bad, &band_psd, 0..253, 0, false, &NO_DELTA, &mut mask).is_err());
        bad.sr_code = 0;
        bad.sr_shift = 64;
        assert!(calc_mask(&bad, &band_psd, 0..253, 0, false, &NO_DELTA, &mut mask).is_err());
    }

    #[test]
    fn lfe_skips_the_lowcomp_step_of_band_six() {
        let mut band_psd = [1000_i16; 50];
        band_psd[6] = 900;
        let (mut with_lfe, mut without) = ([0_i16; 50], [0_i16; 50]);
        calc_mask(&params(), &band_psd, 0..7, 0x080, true, &NO_DELTA, &mut with_lfe).unwrap();
        calc_mask(&params(), &band_psd, 0..7, 0x080, false, &NO_DELTA, &mut without).unwrap();
        assert_eq!(with_lfe[..6], without[..6]);
    }

    proptest::proptest! {
        #[test]
        fn random_inputs_never_panic(
            exp in proptest::collection::vec(proptest::num::i8::ANY, 0..300),
            band_psd in proptest::collection::vec(proptest::num::i16::ANY, 0..60),
            start in 0_usize..300,
            end in 0_usize..300,
            fast_gain in -2000_i32..2000,
            sr_code in 0_usize..4,
            sr_shift in 0_usize..4,
        ) {
            let (mut psd, mut bp, mut mask) = ([0_i16; 256], [0_i16; 50], [0_i16; 50]);
            let _ = calc_psd(&exp, start, end, &mut psd, &mut bp);
            let mut p = params();
            p.sr_code = sr_code;
            p.sr_shift = sr_shift;
            let _ = calc_mask(&p, &band_psd, start..end, fast_gain, start % 2 == 0, &NO_DELTA, &mut mask);
        }
    }
}
