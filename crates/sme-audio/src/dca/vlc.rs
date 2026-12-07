// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2004 Gildas Bazin
// Copyright (C) 2007 Konstantin Shishkov
// Copyright (c) 2000, 2001 Fabrice Bellard
// Copyright (c) 2002-2004 Michael Niedermayer <michaelni@gmx.at>
// Copyright (c) 2010 Loren Merritt
// Copyright (c) Stratos Contributors. Modified: ported to Rust (canonical codes decoded by search), 2026-11-06.
// Derived from: ffmpeg/libavcodec/dcahuff.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/vlc.c @ 1041abdc962f
//! The prefix codes of the DTS core (`ff_dca_init_vlcs`). FFmpeg builds each from a list of code lengths
//! (`ff_vlc_init_from_lengths`): codes are assigned in list order, each one the previous plus `2^-len`; decoding here
//! searches the sorted left-aligned codes instead of walking FFmpeg's multi-level table, which gives the same symbols.

use super::bits::Bits;
use super::tables::{QUANT_INDEX_GROUP_SIZE, VLC_SRC_TABLES};
use std::sync::OnceLock;

/// `DCA_CODE_BOOKS`.
pub(crate) const CODE_BOOKS: usize = 10;
/// `ff_dca_bitalloc_sizes`: codes per quantization index table.
const BITALLOC_SIZES: [usize; CODE_BOOKS] = [3, 5, 7, 9, 13, 17, 25, 33, 65, 129];
/// `ff_dca_bitalloc_offsets`: symbol offset per quantization index table.
const BITALLOC_OFFSETS: [i32; CODE_BOOKS] = [-1, -2, -3, -4, -6, -8, -12, -16, -32, -64];
/// Bit allocation tables: five of 12 codes, symbol offset 1.
const BIT_ALLOCATION_TABLES: usize = 5;
/// Scale factor tables: five of 129 codes, symbol offset -64.
const SCALE_FACTOR_TABLES: usize = 5;
/// Transition mode tables: four of 4 codes.
const TRANSITION_MODE_TABLES: usize = 4;

/// One prefix code.
#[derive(Debug, Clone)]
pub(crate) struct Vlc {
    /// Left-aligned codes in ascending order.
    codes: Vec<u32>,
    lens: Vec<u8>,
    symbols: Vec<i32>,
}

impl Vlc {
    /// `ff_vlc_init_from_lengths` for `(symbol, length)` pairs; `None` for a table FFmpeg would refuse.
    fn from_lengths(pairs: &[(u8, u8)], offset: i32) -> Option<Self> {
        let mut vlc = Self {
            codes: Vec::with_capacity(pairs.len()),
            lens: Vec::with_capacity(pairs.len()),
            symbols: Vec::with_capacity(pairs.len()),
        };
        let mut code: u64 = 0;
        for &(symbol, len) in pairs {
            if len == 0 || len > 32 {
                return None;
            }
            let unit = 1u64 << (32 - u32::from(len));
            if code & (unit - 1) != 0 {
                return None;
            }
            vlc.codes.push(u32::try_from(code).ok()?);
            vlc.lens.push(len);
            vlc.symbols.push(i32::from(symbol).checked_add(offset)?);
            code += unit;
            if code > u64::from(u32::MAX) + 1 {
                return None;
            }
        }
        Some(vlc)
    }

    /// `get_vlc2`: the symbol of the next code, or `None` for bits that match no code.
    pub(crate) fn decode(&self, bits: &mut Bits<'_>) -> Option<i32> {
        let window = bits.peek32();
        let index = self.codes.partition_point(|&code| code <= window).checked_sub(1)?;
        let code = *self.codes.get(index)?;
        let len = u32::from(*self.lens.get(index)?);
        if (window ^ code) >> (32 - len) != 0 {
            return None;
        }
        bits.skip(len as usize);
        self.symbols.get(index).copied()
    }
}

/// Every table the core decoder uses.
#[derive(Debug)]
pub(crate) struct VlcSet {
    /// `ff_dca_vlc_quant_index[book][selector]`.
    pub(crate) quant_index: Vec<Vec<Vlc>>,
    /// `ff_dca_vlc_bit_allocation`.
    pub(crate) bit_allocation: Vec<Vlc>,
    /// `ff_dca_vlc_scale_factor`.
    pub(crate) scale_factor: Vec<Vlc>,
    /// `ff_dca_vlc_transition_mode`.
    pub(crate) transition_mode: Vec<Vlc>,
}

impl VlcSet {
    /// The shared tables, built on first use (`ff_dca_init_vlcs`).
    pub(crate) fn get() -> Option<&'static Self> {
        static SET: OnceLock<Option<VlcSet>> = OnceLock::new();
        SET.get_or_init(Self::build).as_ref()
    }

    fn build() -> Option<Self> {
        let mut at = 0usize;
        let mut take = |count: usize, offset: i32| -> Option<Vlc> {
            let pairs = VLC_SRC_TABLES.get(at..at.checked_add(count)?)?;
            at += count;
            Vlc::from_lengths(pairs, offset)
        };
        let mut quant_index = Vec::with_capacity(CODE_BOOKS);
        for (book, &size) in BITALLOC_SIZES.iter().enumerate() {
            let groups = usize::from(*QUANT_INDEX_GROUP_SIZE.get(book)?);
            let offset = *BITALLOC_OFFSETS.get(book)?;
            let mut row = Vec::with_capacity(groups);
            for _ in 0..groups {
                row.push(take(size, offset)?);
            }
            quant_index.push(row);
        }
        let mut bit_allocation = Vec::new();
        for _ in 0..BIT_ALLOCATION_TABLES {
            bit_allocation.push(take(12, 1)?);
        }
        let mut scale_factor = Vec::new();
        for _ in 0..SCALE_FACTOR_TABLES {
            scale_factor.push(take(129, -64)?);
        }
        let mut transition_mode = Vec::new();
        for _ in 0..TRANSITION_MODE_TABLES {
            transition_mode.push(take(4, 0)?);
        }
        Some(Self {
            quant_index,
            bit_allocation,
            scale_factor,
            transition_mode,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_table_builds_and_its_codes_decode_to_their_symbols() {
        let set = VlcSet::get().expect("tables build");
        assert_eq!(set.quant_index.len(), CODE_BOOKS);
        assert_eq!(set.bit_allocation.len(), 5);
        assert_eq!(set.scale_factor.len(), 5);
        assert_eq!(set.transition_mode.len(), 4);
        // Each code, written out in full, decodes to its own symbol and consumes its own length.
        let all = set
            .quant_index
            .iter()
            .flatten()
            .chain(&set.bit_allocation)
            .chain(&set.scale_factor)
            .chain(&set.transition_mode);
        for vlc in all {
            for ((&code, &len), &symbol) in vlc.codes.iter().zip(&vlc.lens).zip(&vlc.symbols) {
                let bytes = code.to_be_bytes();
                let mut bits = Bits::new(&bytes);
                assert_eq!(vlc.decode(&mut bits), Some(symbol));
                assert_eq!(bits.position(), usize::from(len));
            }
        }
    }

    #[test]
    fn from_lengths_refuses_an_overdetermined_tree() {
        assert!(Vlc::from_lengths(&[(0, 1), (1, 1), (2, 1)], 0).is_none());
        assert!(Vlc::from_lengths(&[(0, 1), (1, 2), (2, 2)], 0).is_some());
    }
}
