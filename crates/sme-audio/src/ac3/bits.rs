// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.
//! A bounds-checked MSB-first bit reader for the decoders. Reads past the end are an error, never a panic and never
//! stale data.

use super::Ac3Error;

/// The bit reader.
#[derive(Debug, Clone)]
pub struct BitReader<'a> {
    data: &'a [u8],
    pos: usize,
}

const EOF: Ac3Error = Ac3Error::new("bit stream ends inside a syntax element");

impl<'a> BitReader<'a> {
    /// Starts at the first bit of `data`.
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    /// Bits consumed so far.
    pub fn position(&self) -> usize {
        self.pos
    }

    /// Bits left.
    pub fn bits_left(&self) -> usize {
        self.data.len().saturating_mul(8).saturating_sub(self.pos)
    }

    /// Reads `count` bits (0 to 32) as an unsigned number.
    pub fn get(&mut self, count: u32) -> Result<u32, Ac3Error> {
        if count > 32 || usize::try_from(count).map_err(|_| EOF)? > self.bits_left() {
            return Err(EOF);
        }
        let first = self.pos / 8;
        let shift = self.pos % 8;
        let mut acc = 0_u64;
        for i in 0..5 {
            acc = (acc << 8) | u64::from(self.data.get(first + i).copied().unwrap_or(0));
        }
        // 40 bits hold at most 7 leading bits to skip and 32 to take
        let value = (acc >> (40 - shift - count as usize)) & ((1_u64 << count) - 1);
        self.pos += count as usize;
        u32::try_from(value).map_err(|_| EOF)
    }

    /// Reads one bit as a flag.
    pub fn flag(&mut self) -> Result<bool, Ac3Error> {
        Ok(self.get(1)? != 0)
    }

    /// Reads `count` bits (1 to 32) as a two's complement number.
    pub fn get_signed(&mut self, count: u32) -> Result<i32, Ac3Error> {
        let raw = self.get(count)?;
        if count == 0 {
            return Ok(0);
        }
        let shift = 32 - count;
        Ok(((raw << shift) as i32) >> shift)
    }

    /// Skips `count` bits.
    pub fn skip(&mut self, count: usize) -> Result<(), Ac3Error> {
        if count > self.bits_left() {
            return Err(EOF);
        }
        self.pos += count;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_across_byte_boundaries() {
        let data = [0b1010_1100, 0b0101_0011, 0xff, 0x00, 0x80];
        let mut r = BitReader::new(&data);
        assert_eq!(r.get(3).unwrap(), 0b101);
        assert_eq!(r.get(7).unwrap(), 0b011_0001);
        assert_eq!(r.get(0).unwrap(), 0);
        assert_eq!(r.position(), 10);
        assert_eq!(
            r.get(30).unwrap(),
            0b01_0011_1111_1111_0000_0000_1000_0000 & 0x3fff_ffff
        );
        assert!(r.get(1).is_err());
    }

    #[test]
    fn reads_32_bits_at_any_alignment() {
        let data = [0xde, 0xad, 0xbe, 0xef, 0x12, 0x34];
        for shift in 0..8_u32 {
            let mut r = BitReader::new(&data);
            r.skip(shift as usize).unwrap();
            let want = (u64::from_be_bytes([0, 0, 0xde, 0xad, 0xbe, 0xef, 0x12, 0x34]) >> (16 - shift)) & 0xffff_ffff;
            assert_eq!(u64::from(r.get(32).unwrap()), want, "shift {shift}");
        }
    }

    #[test]
    fn signed_reads_extend_the_sign() {
        let data = [0b1110_0000, 0b0111_1111];
        let mut r = BitReader::new(&data);
        assert_eq!(r.get_signed(3).unwrap(), -1);
        assert_eq!(r.get_signed(5).unwrap(), 0);
        assert_eq!(r.get_signed(8).unwrap(), 127);
        assert_eq!(r.bits_left(), 0);
    }

    #[test]
    fn reads_past_the_end_fail_without_consuming() {
        let mut r = BitReader::new(&[0xff]);
        assert!(r.get(9).is_err());
        assert!(r.skip(9).is_err());
        assert!(r.get(33).is_err());
        assert_eq!(r.get(8).unwrap(), 0xff);
    }
}
