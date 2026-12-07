// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.
//! The big-endian bit reader of `get_bits.h` as the DTS decoder uses it: reads past the end give zero bits (FFmpeg's
//! packets carry zero padding) and the position keeps counting, so `bits_left()` goes negative exactly like
//! `get_bits_left()`; the callers test it where FFmpeg does.

/// A reader over the bytes of a packet.
#[derive(Debug, Clone)]
pub(crate) struct Bits<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Bits<'a> {
    /// Starts at the first bit of `data` (`init_get_bits8`).
    pub(crate) fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    /// `get_bits_count`.
    #[cfg(test)]
    pub(crate) fn position(&self) -> usize {
        self.pos
    }

    /// `get_bits_left`: negative once the reader is past the end.
    pub(crate) fn bits_left(&self) -> i64 {
        i64::try_from(self.data.len().saturating_mul(8)).unwrap_or(i64::MAX)
            - i64::try_from(self.pos).unwrap_or(i64::MAX)
    }

    /// The next 64 bits from the byte holding the current bit, zero padded.
    fn window(&self) -> u64 {
        let byte = self.pos >> 3;
        let mut word = [0u8; 8];
        for (i, slot) in word.iter_mut().enumerate() {
            *slot = byte
                .checked_add(i)
                .and_then(|at| self.data.get(at))
                .copied()
                .unwrap_or(0);
        }
        u64::from_be_bytes(word)
    }

    /// The next 32 bits without consuming them, aligned to the most significant bit (`show_bits_long(.., 32)`).
    pub(crate) fn peek32(&self) -> u32 {
        // The window holds 64 bits from a byte boundary; a shift by up to 7 leaves at least 57.
        let shifted = self.window() << (self.pos & 7);
        (shifted >> 32) as u32
    }

    /// `get_bits` / `get_bits_long` for 0 to 32 bits.
    pub(crate) fn get(&mut self, count: u32) -> u32 {
        if count == 0 {
            return 0;
        }
        let count = count.min(32);
        let value = self.peek32() >> (32 - count);
        self.pos = self.pos.saturating_add(count as usize);
        value
    }

    /// `get_bits1`.
    pub(crate) fn flag(&mut self) -> bool {
        self.get(1) != 0
    }

    /// `get_sbits`: `count` bits as a two's complement number (0 gives 0).
    pub(crate) fn get_signed(&mut self, count: u32) -> i32 {
        if count == 0 {
            return 0;
        }
        let raw = self.get(count);
        let shift = 32 - count.min(32);
        ((raw << shift) as i32) >> shift
    }

    /// `skip_bits` / `skip_bits_long`.
    pub(crate) fn skip(&mut self, count: usize) {
        self.pos = self.pos.saturating_add(count);
    }

    /// `ff_dca_seek_bits`: moves to `bit`, or reports that it is past the end.
    #[cfg(test)]
    pub(crate) fn seek(&mut self, bit: usize) -> bool {
        if bit > self.data.len().saturating_mul(8) {
            return false;
        }
        self.pos = bit;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn get_reads_across_bytes_and_pads_with_zeros() {
        let mut bits = Bits::new(&[0b1010_1010, 0xff]);
        assert_eq!(bits.get(3), 0b101);
        assert_eq!(bits.get(8), 0b0101_0111);
        assert_eq!(bits.bits_left(), 5);
        assert_eq!(bits.get(8), 0b1111_1000);
        assert_eq!(bits.bits_left(), -3);
        assert_eq!(bits.get(32), 0);
    }

    #[test]
    fn get_signed_extends_the_sign() {
        let mut bits = Bits::new(&[0b1110_0000]);
        assert_eq!(bits.get_signed(3), -1);
        assert_eq!(bits.get_signed(0), 0);
    }

    #[test]
    fn peek32_and_seek_follow_the_position() {
        let mut bits = Bits::new(&[0x12, 0x34, 0x56, 0x78, 0x9a]);
        bits.skip(4);
        assert_eq!(bits.peek32(), 0x2345_6789);
        assert!(bits.seek(8));
        assert_eq!(bits.get(8), 0x34);
        assert!(!bits.seek(41));
    }
}
