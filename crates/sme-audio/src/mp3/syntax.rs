// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2001, 2002 Fabrice Bellard
// Copyright (c) Stratos Contributors. Modified: port Layer III side information and scalefactor parsing.
// Derived from: ffmpeg/libavcodec/mpegaudiodec_template.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/mpegaudiodec_common.c @ 1041abdc962f

//! Bounded Layer III side information and scalefactors for one audio frame.

use crate::ac3::Ac3Error;
use crate::ac3::bits::BitReader;

type Result<T> = std::result::Result<T, Ac3Error>;
const INVALID: Ac3Error = Ac3Error::new("invalid MPEG Layer III side information");

pub(super) const SAMPLES: usize = 576;

pub(super) const LONG_BANDS: [[u8; 22]; 9] = [
    [
        4, 4, 4, 4, 4, 4, 6, 6, 8, 8, 10, 12, 16, 20, 24, 28, 34, 42, 50, 54, 76, 158,
    ],
    [
        4, 4, 4, 4, 4, 4, 6, 6, 6, 8, 10, 12, 16, 18, 22, 28, 34, 40, 46, 54, 54, 192,
    ],
    [
        4, 4, 4, 4, 4, 4, 6, 6, 8, 10, 12, 16, 20, 24, 30, 38, 46, 56, 68, 84, 102, 26,
    ],
    [
        6, 6, 6, 6, 6, 6, 8, 10, 12, 14, 16, 20, 24, 28, 32, 38, 46, 52, 60, 68, 58, 54,
    ],
    [
        6, 6, 6, 6, 6, 6, 8, 10, 12, 14, 16, 18, 22, 26, 32, 38, 46, 54, 62, 70, 76, 36,
    ],
    [
        6, 6, 6, 6, 6, 6, 8, 10, 12, 14, 16, 20, 24, 28, 32, 38, 46, 52, 60, 68, 58, 54,
    ],
    [
        6, 6, 6, 6, 6, 6, 8, 10, 12, 14, 16, 20, 24, 28, 32, 38, 46, 52, 60, 68, 58, 54,
    ],
    [
        6, 6, 6, 6, 6, 6, 8, 10, 12, 14, 16, 20, 24, 28, 32, 38, 46, 52, 60, 68, 58, 54,
    ],
    [
        12, 12, 12, 12, 12, 12, 16, 20, 24, 28, 32, 40, 48, 56, 64, 76, 90, 2, 2, 2, 2, 2,
    ],
];

pub(super) const SHORT_BANDS: [[u8; 13]; 9] = [
    [4, 4, 4, 4, 6, 8, 10, 12, 14, 18, 22, 30, 56],
    [4, 4, 4, 4, 6, 6, 10, 12, 14, 16, 20, 26, 66],
    [4, 4, 4, 4, 6, 8, 12, 16, 20, 26, 34, 42, 12],
    [4, 4, 4, 6, 6, 8, 10, 14, 18, 26, 32, 42, 18],
    [4, 4, 4, 6, 8, 10, 12, 14, 18, 24, 32, 44, 12],
    [4, 4, 4, 6, 8, 10, 12, 14, 18, 24, 30, 40, 18],
    [4, 4, 4, 6, 8, 10, 12, 14, 18, 24, 30, 40, 18],
    [4, 4, 4, 6, 8, 10, 12, 14, 18, 24, 30, 40, 18],
    [8, 8, 8, 12, 16, 20, 24, 28, 36, 2, 2, 2, 26],
];

const SLEN: [[u32; 16]; 2] = [
    [0, 0, 0, 0, 3, 1, 1, 1, 2, 2, 2, 3, 3, 3, 4, 4],
    [0, 1, 2, 3, 0, 1, 2, 3, 1, 2, 3, 1, 2, 3, 2, 3],
];

const LSF_BANDS: [[[usize; 4]; 3]; 3] = [
    [[6, 5, 5, 5], [9, 9, 9, 9], [6, 9, 9, 9]],
    [[6, 5, 7, 3], [9, 9, 12, 6], [6, 9, 12, 6]],
    [[11, 10, 0, 0], [18, 18, 0, 0], [15, 18, 0, 0]],
];

pub(super) const PREEMPHASIS: [i16; 22] = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 3, 3, 3, 2, 0];

#[derive(Clone, Copy, Default)]
pub(super) struct Granule {
    pub data_bits: usize,
    pub gain: i16,
    pub block_type: usize,
    pub mixed: bool,
    pub subblock_gain: [i16; 3],
    pub tables: [usize; 3],
    pub region_ends: [usize; 3],
    pub count1_table: usize,
    pub preemphasis: bool,
    pub scale_shift: u32,
    pub compression: usize,
}

pub(super) struct SideInfo {
    pub reservoir_bytes: usize,
    pub reuse: [u32; 2],
    pub granules: [[Granule; 2]; 2],
}

impl SideInfo {
    pub(super) fn read(bytes: &[u8], rate_index: usize, channels: usize, ms_only: bool) -> Result<Self> {
        let lsf = rate_index >= 3;
        let bands = LONG_BANDS.get(rate_index).ok_or(INVALID)?;
        let mut bits = BitReader::new(bytes);
        let reservoir_bytes = bits.get(if lsf { 8 } else { 9 })? as usize;
        bits.skip(match (lsf, channels) {
            (true, 1 | 2) => channels,
            (false, 1) => 5,
            (false, 2) => 3,
            _ => return Err(INVALID),
        })?;
        let mut reuse = [0; 2];
        if !lsf {
            for flags in reuse.iter_mut().take(channels) {
                *flags = bits.get(4)?;
            }
        }
        let mut granules = [[Granule::default(); 2]; 2];
        for row in granules.iter_mut().take(if lsf { 1 } else { 2 }) {
            for g in row.iter_mut().take(channels) {
                g.data_bits = bits.get(12)? as usize;
                let pairs = bits.get(9)? as usize;
                if pairs > SAMPLES / 2 {
                    return Err(INVALID);
                }
                g.gain = bits.get(8)? as i16 - if ms_only { 2 } else { 0 };
                g.compression = bits.get(if lsf { 9 } else { 4 })? as usize;
                let (first_end, second_end) = if bits.flag()? {
                    g.block_type = bits.get(2)? as usize;
                    if g.block_type == 0 {
                        return Err(INVALID);
                    }
                    g.mixed = bits.flag()?;
                    for table in g.tables.iter_mut().take(2) {
                        *table = bits.get(5)? as usize;
                    }
                    for gain in &mut g.subblock_gain {
                        *gain = bits.get(3)? as i16 * 8;
                    }
                    let first = match (rate_index, g.block_type) {
                        (8, 2) => 72,
                        (8, _) => 108,
                        (3..=7, 1 | 3) => 54,
                        _ => 36,
                    };
                    (first, SAMPLES)
                } else {
                    for table in &mut g.tables {
                        *table = bits.get(5)? as usize;
                    }
                    let first = bits.get(4)? as usize + 1;
                    let second = (first + bits.get(3)? as usize + 1).min(bands.len());
                    let samples = |end: usize| bands.iter().take(end).map(|&n| usize::from(n)).sum();
                    (samples(first), samples(second))
                };
                let used = pairs * 2;
                g.region_ends = [first_end.min(used), second_end.min(used), used];
                g.preemphasis = !lsf && bits.flag()?;
                g.scale_shift = bits.get(1)? + 1;
                g.count1_table = bits.get(1)? as usize;
            }
        }
        if bits.bits_left() != 0 {
            return Err(INVALID);
        }
        Ok(Self {
            reservoir_bytes,
            reuse,
            granules,
        })
    }
}

impl Granule {
    pub(super) fn bands(self, rate_index: usize) -> (usize, usize) {
        match (self.block_type, self.mixed, rate_index) {
            (2, true, 0..=2) => (8, 3),
            (2, true, _) => (6, 3),
            (2, false, _) => (0, 0),
            _ => (22, 13),
        }
    }

    pub(super) fn read_scales(
        &mut self,
        bits: &mut BitReader<'_>,
        lsf: bool,
        reuse: u32,
        previous: &[u8; 40],
    ) -> Result<[u8; 40]> {
        let mut scales = [0; 40];
        let (widths, counts) = if lsf {
            let shape = if self.block_type == 2 {
                if self.mixed { 2 } else { 1 }
            } else {
                0
            };
            let code = self.compression as u32;
            let (mut value, bases, table) = match code {
                0..=399 => (code, [5, 4, 4], 0),
                400..=499 => (code - 400, [5, 4, 1], 1),
                _ => (code - 500, [3, 1, 1], 2),
            };
            self.preemphasis = table == 2;
            let mut widths = [0; 4];
            for (slot, radix) in widths.iter_mut().skip(1).zip(bases).rev() {
                *slot = value % radix;
                value /= radix;
            }
            widths[0] = value;
            (
                widths,
                *LSF_BANDS.get(table).and_then(|row| row.get(shape)).ok_or(INVALID)?,
            )
        } else {
            let first = *SLEN[0].get(self.compression).ok_or(INVALID)?;
            let second = *SLEN[1].get(self.compression).ok_or(INVALID)?;
            if self.block_type == 2 {
                ([first, second, 0, 0], [if self.mixed { 17 } else { 18 }, 18, 0, 0])
            } else {
                ([first, first, second, second], [6, 5, 5, 5])
            }
        };
        let mut at = 0;
        for (index, (width, count)) in widths.into_iter().zip(counts).enumerate() {
            let end = at + count;
            let group = scales.get_mut(at..end).ok_or(INVALID)?;
            if !lsf && self.block_type != 2 && reuse & (8 >> index) != 0 {
                group.copy_from_slice(previous.get(at..end).ok_or(INVALID)?);
            } else if width != 0 {
                for scale in group {
                    *scale = bits.get(width)? as u8;
                }
            }
            at = end;
        }
        Ok(scales)
    }
}
