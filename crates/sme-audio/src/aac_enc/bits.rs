// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.
//! An MSB-first bit writer for the AAC encoder (what `put_bits.h` does for it): `put` up to 32 bits, signed values,
//! byte alignment and the bit count. It grows as needed; the encoder bounds a frame by its own rate control.

/// The writer.
#[derive(Debug, Default, Clone)]
pub struct BitWriter {
    bytes: Vec<u8>,
    acc: u64,
    acc_bits: u32,
}

impl BitWriter {
    /// An empty writer.
    pub fn new() -> Self {
        Self::default()
    }

    /// Writes the low `count` bits of `value` (0 to 32), most significant first.
    pub fn put(&mut self, count: u32, value: u32) {
        if count == 0 {
            return;
        }
        let count = count.min(32);
        let masked = if count == 32 {
            u64::from(value)
        } else {
            u64::from(value) & ((1_u64 << count) - 1)
        };
        self.acc = (self.acc << count) | masked;
        self.acc_bits += count;
        while self.acc_bits >= 8 {
            self.acc_bits -= 8;
            self.bytes.push(((self.acc >> self.acc_bits) & 0xFF) as u8);
        }
        self.acc &= (1_u64 << self.acc_bits) - 1;
    }

    /// Writes the low `count` bits of a signed value (`put_sbits`).
    pub fn put_signed(&mut self, count: u32, value: i32) {
        self.put(count, value as u32);
    }

    /// Bits written so far (`put_bits_count`).
    pub fn count(&self) -> usize {
        self.bytes.len() * 8 + self.acc_bits as usize
    }

    /// Pads with zero bits to the next byte boundary (`align_put_bits`).
    pub fn align(&mut self) {
        let pad = (8 - self.acc_bits % 8) % 8;
        self.put(pad, 0);
    }

    /// The bytes, the last one padded with zero bits (`flush_put_bits`).
    pub fn finish(mut self) -> Vec<u8> {
        self.align();
        self.bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn put_writes_msb_first_and_counts_bits() {
        let mut w = BitWriter::new();
        w.put(3, 0b101);
        w.put(13, 0x1ABC);
        assert_eq!(w.count(), 16);
        w.put(32, 0xDEAD_BEEF);
        w.put_signed(4, -1);
        w.align();
        assert_eq!(w.finish(), vec![0xBA, 0xBC, 0xDE, 0xAD, 0xBE, 0xEF, 0xF0]);
    }

    #[test]
    fn put_zero_bits_is_a_no_op() {
        let mut w = BitWriter::new();
        w.put(0, 0xFFFF_FFFF);
        assert_eq!(w.count(), 0);
        assert!(w.finish().is_empty());
    }
}
