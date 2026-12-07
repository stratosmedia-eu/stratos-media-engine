// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2005-2006 Oded Shimon ( ods15 ods15 dyndns org )
// Copyright (c) 2006-2007 Maxim Gavrilov ( maxim.gavrilov gmail com )
// Copyright (c) 2008-2013 Alex Converse <alex.converse@gmail.com>
// Copyright (c) 2006 Justin Ruggles <justin.ruggles@gmail.com>
// Copyright (c) Stratos Contributors. Modified: bounded LC channel syntax and filtering, AUD-02a.
// Derived from: jellyfin-ffmpeg/libavcodec/aac/aacdec.c @ 7250de8375a4
// Derived from: jellyfin-ffmpeg/libavcodec/aac/aacdec_dsp_template.c @ 7250de8375a4
// Derived from: jellyfin-ffmpeg/libavcodec/aactab.c @ 7250de8375a4
// Derived from: jellyfin-ffmpeg/libavcodec/lpc_functions.h @ 7250de8375a4

use super::spectral::{noise_band, scale_delta, spectral_band};
use super::synthesis::LONG;
use crate::aac_enc::tables::{
    SWB_OFFSET_128, SWB_OFFSET_1024, TNS_MAX_BANDS_128, TNS_MAX_BANDS_1024, TNS_TMP2_MAP_0_4,
};
use crate::aac_enc::{POW_SF2_ZERO, Tables, libm::cbrtf};
use crate::ac3::bits::BitReader;
use std::ops::Range;

const SHORT: usize = 128;
const NOISE: u8 = 13;
const INTENSITY: u8 = 14;
const TNS_ORDER: usize = 12;
const REFLECTION: [&[f32]; 4] = [
    &[
        0.0,
        -0.433_883_73,
        -0.781_831_5,
        -0.974_927_9,
        0.984_807_73_f64 as f32,
        0.866_025_4,
        0.642_787_6,
        0.342_020_15,
    ],
    &TNS_TMP2_MAP_0_4,
    &[0.0, -0.433_883_73, 0.642_787_6, 0.342_020_15],
    &[
        0.0,
        -0.207_911_7,
        -0.406_736_64,
        -0.587_785_24,
        0.673_695_6,
        0.526_432_16,
        0.361_241_67,
        0.183_749_51,
    ],
];

#[derive(Clone)]
pub(super) struct Ics {
    pub(super) sequence: u8,
    pub(super) kbd: bool,
    groups: Vec<usize>,
    bands: usize,
    offsets: &'static [u16],
    tns_bands: usize,
}

impl Ics {
    pub(super) fn read(bits: &mut BitReader<'_>, rate: usize) -> Option<Self> {
        if bits.flag().ok()? {
            return None;
        }
        let sequence = bits.get(2).ok()? as u8;
        let kbd = bits.flag().ok()?;
        let mut groups = vec![1];
        let (bands, offsets, tns_bands) = if sequence == 2 {
            let bands = bits.get(4).ok()? as usize;
            for _ in 0..7 {
                if bits.flag().ok()? {
                    *groups.last_mut()? += 1;
                } else {
                    groups.push(1);
                }
            }
            (bands, *SWB_OFFSET_128.get(rate)?, *TNS_MAX_BANDS_128.get(rate)?)
        } else {
            let bands = bits.get(6).ok()? as usize;
            if bits.flag().ok()? {
                return None;
            }
            (bands, *SWB_OFFSET_1024.get(rate)?, *TNS_MAX_BANDS_1024.get(rate)?)
        };
        (bands < offsets.len()).then_some(Self {
            sequence,
            kbd,
            groups,
            bands,
            offsets,
            tns_bands: usize::from(tns_bands),
        })
    }

    pub(super) fn short(&self) -> bool {
        self.sequence == 2
    }

    fn band(&self, window: usize, band: usize) -> Option<Range<usize>> {
        let origin = window * SHORT;
        Some(origin + usize::from(*self.offsets.get(band)?)..origin + usize::from(*self.offsets.get(band + 1)?))
    }
}

pub(super) struct Channel {
    pub(super) ics: Ics,
    pub(super) coefficients: Vec<f32>,
    books: Vec<u8>,
    scales: Vec<f32>,
    tns: Vec<Tns>,
}

struct Tns {
    range: Range<usize>,
    reverse: bool,
    reflection: Vec<f32>,
}

fn sections(bits: &mut BitReader<'_>, ics: &Ics) -> Option<Vec<u8>> {
    let width = if ics.short() { 3 } else { 5 };
    let escape = (1 << width) - 1;
    let mut books = Vec::new();
    for _ in &ics.groups {
        let mut used = 0;
        while used < ics.bands {
            let book = bits.get(4).ok()? as u8;
            if book == 12 {
                return None;
            }
            let mut run = 0;
            loop {
                let more = bits.get(width).ok()?;
                run += more as usize;
                if run > ics.bands - used {
                    return None;
                }
                if more != escape {
                    break;
                }
            }
            if run == 0 {
                return None;
            }
            used += run;
            books.resize(books.len() + run, book);
        }
    }
    Some(books)
}

fn scales(bits: &mut BitReader<'_>, books: &[u8], gain: i32, tables: &Tables) -> Option<Vec<f32>> {
    let (mut gain, mut noise, mut intensity) = (gain, gain - 90, 0i32);
    let mut first_noise = true;
    books
        .iter()
        .map(|&book| {
            Some(match book {
                0 => 0.0,
                INTENSITY..=15 => {
                    intensity += scale_delta(bits)?;
                    tables.pow2sf(POW_SF2_ZERO - intensity.clamp(-155, 100))
                }
                NOISE => {
                    noise += if first_noise {
                        i32::try_from(bits.get(9).ok()?).ok()? - 256
                    } else {
                        scale_delta(bits)?
                    };
                    first_noise = false;
                    -tables.pow2sf(POW_SF2_ZERO + noise.clamp(-100, 155))
                }
                _ => {
                    gain += scale_delta(bits)?;
                    if !(0..=255).contains(&gain) {
                        return None;
                    }
                    -tables.pow2sf(POW_SF2_ZERO + gain - 100)
                }
            })
        })
        .collect()
}

fn pulses(bits: &mut BitReader<'_>, ics: &Ics) -> Option<Vec<(usize, f32)>> {
    if !bits.flag().ok()? {
        return Some(Vec::new());
    }
    if ics.short() {
        return None;
    }
    let count = bits.get(2).ok()? + 1;
    let band = bits.get(6).ok()? as usize;
    let mut position = usize::from(*ics.offsets.get(band)?);
    (0..count)
        .map(|_| {
            position += bits.get(5).ok()? as usize;
            let amplitude = bits.get(4).ok()? as f32;
            (position < LONG).then_some((position, amplitude))
        })
        .collect()
}

fn filters(bits: &mut BitReader<'_>, ics: &Ics) -> Option<Vec<Tns>> {
    let mut out = Vec::new();
    if !bits.flag().ok()? {
        return Some(out);
    }
    let short = ics.short();
    for window in 0..if short { 8 } else { 1 } {
        let count = bits.get(if short { 1 } else { 2 }).ok()?;
        if count == 0 {
            continue;
        }
        let resolution = bits.get(1).ok()?;
        let mut top = ics.offsets.len().checked_sub(1)?;
        for _ in 0..count {
            let length = bits.get(if short { 4 } else { 6 }).ok()? as usize;
            let bottom = top.saturating_sub(length);
            let order = bits.get(if short { 3 } else { 5 }).ok()? as usize;
            if order > if short { 7 } else { TNS_ORDER } {
                return None;
            }
            if order != 0 {
                let reverse = bits.flag().ok()?;
                let compressed = bits.get(1).ok()?;
                let table = *REFLECTION.get((2 * compressed + resolution) as usize)?;
                let width = resolution + 3 - compressed;
                let reflection = (0..order)
                    .map(|_| table.get(bits.get(width).ok()? as usize).copied())
                    .collect::<Option<_>>()?;
                let last = ics.bands.min(ics.tns_bands);
                let offset = |sfb: usize| Some(window * SHORT + usize::from(*ics.offsets.get(sfb.min(last))?));
                out.push(Tns {
                    range: offset(bottom)?..offset(top)?,
                    reverse,
                    reflection,
                });
            }
            top = bottom;
        }
    }
    Some(out)
}

impl Channel {
    pub(super) fn read(
        bits: &mut BitReader<'_>,
        rate: usize,
        shared: Option<&Ics>,
        tables: &Tables,
        random: &mut u32,
    ) -> Option<Self> {
        let gain = i32::try_from(bits.get(8).ok()?).ok()?;
        let ics = if let Some(shared) = shared {
            shared.clone()
        } else {
            Ics::read(bits, rate)?
        };
        let books = sections(bits, &ics)?;
        let scales = scales(bits, &books, gain, tables)?;
        let pulses = pulses(bits, &ics)?;
        let tns = filters(bits, &ics)?;
        if bits.flag().ok()? {
            return None; // gain control is outside LC
        }
        let mut coefficients = vec![0.0; LONG];
        let mut origin = 0;
        for (group, &length) in ics.groups.iter().enumerate() {
            for band in 0..ics.bands {
                let index = group * ics.bands + band;
                let book = *books.get(index)?;
                let scale = *scales.get(index)?;
                for window in origin..origin + length {
                    let dst = coefficients.get_mut(ics.band(window, band)?)?;
                    match book {
                        1..=11 => spectral_band(bits, book, scale, dst)?,
                        NOISE => noise_band(dst, scale, random)?,
                        _ => {}
                    }
                }
            }
            origin += length;
        }
        for (position, amplitude) in pulses {
            let band = ics
                .offsets
                .partition_point(|&offset| usize::from(offset) <= position)
                .checked_sub(1)?;
            if band >= ics.bands || books.get(band) == Some(&NOISE) {
                continue;
            }
            let scale = *scales.get(band)?;
            if scale != 0.0 {
                let out = coefficients.get_mut(position)?;
                let value = *out / scale;
                let quantized = if value == 0.0 {
                    -amplitude
                } else {
                    value / value.abs().sqrt().sqrt() + amplitude.copysign(value)
                };
                *out = cbrtf(quantized.abs()) * quantized * scale;
            }
        }
        Some(Self {
            ics,
            coefficients,
            books,
            scales,
            tns,
        })
    }

    pub(super) fn apply_tns(&mut self) -> Option<()> {
        for filter in &self.tns {
            let mut lpc = [0.0; TNS_ORDER];
            for (order, &coefficient) in filter.reflection.iter().enumerate() {
                let old = lpc;
                let reflection = -coefficient;
                for index in 0..order {
                    *lpc.get_mut(index)? = *old.get(index)? + reflection * *old.get(order - 1 - index)?;
                }
                *lpc.get_mut(order)? = reflection;
            }
            let coefficients = self.coefficients.get_mut(filter.range.clone())?;
            let len = coefficients.len();
            let at = |index: usize| if filter.reverse { len - 1 - index } else { index };
            for i in 0..len {
                let output = at(i);
                for (j, &coefficient) in lpc.iter().take(filter.reflection.len().min(i)).enumerate() {
                    let previous = *coefficients.get(at(i - 1 - j))?;
                    *coefficients.get_mut(output)? -= previous * coefficient;
                }
            }
        }
        Some(())
    }

    pub(super) fn pair(
        bits: &mut BitReader<'_>,
        rate: usize,
        tables: &Tables,
        random: &mut u32,
    ) -> Option<(Self, Self)> {
        let common = if bits.flag().ok()? {
            Some(Ics::read(bits, rate)?)
        } else {
            None
        };
        let mut ms = Vec::new();
        if let Some(ics) = &common {
            let size = ics.groups.len() * ics.bands;
            match bits.get(2).ok()? {
                0 => {}
                1 => ms = (0..size).map(|_| bits.flag().ok()).collect::<Option<_>>()?,
                2 => ms = vec![true; size],
                _ => return None,
            }
        }
        let mut left = Self::read(bits, rate, common.as_ref(), tables, random)?;
        let mut right = Self::read(bits, rate, common.as_ref(), tables, random)?;
        let mut origin = 0;
        for (group, &length) in right.ics.groups.iter().enumerate() {
            for band in 0..right.ics.bands {
                let index = group * right.ics.bands + band;
                let book = *right.books.get(index)?;
                let masked = ms.get(index).copied().unwrap_or(false);
                if book >= INTENSITY {
                    let invert = (book == INTENSITY) ^ masked;
                    let scale = *right.scales.get(index)? * if invert { -1.0 } else { 1.0 };
                    for window in origin..origin + length {
                        let range = right.ics.band(window, band)?;
                        for (out, &input) in right
                            .coefficients
                            .get_mut(range.clone())?
                            .iter_mut()
                            .zip(left.coefficients.get(range)?)
                        {
                            *out = input * scale;
                        }
                    }
                } else if masked && book < NOISE && *left.books.get(index)? < NOISE {
                    for window in origin..origin + length {
                        let range = right.ics.band(window, band)?;
                        for (l, r) in left
                            .coefficients
                            .get_mut(range.clone())?
                            .iter_mut()
                            .zip(right.coefficients.get_mut(range)?)
                        {
                            let difference = *l - *r;
                            *l += *r;
                            *r = difference;
                        }
                    }
                }
            }
            origin += length;
        }
        Some((left, right))
    }
}
