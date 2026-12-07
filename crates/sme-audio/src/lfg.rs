// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2008 Michael Niedermayer
// Copyright (c) Stratos Contributors. Modified: ported to Rust, 2026-10-30.
// Derived from: ffmpeg/libavutil/lfg.c @ 1041abdc962f
// Derived from: ffmpeg/libavutil/lfg.h @ 1041abdc962f
//! FFmpeg's lagged Fibonacci pseudo random generator (`AVLFG`): the decoder's source of dither noise for zero-bit
//! mantissas. The sequence must be FFmpeg's exactly, so the output of a decoder equals FFmpeg's.

use crate::md5;

/// Length of the generator state.
const STATE_LEN: usize = 64;

/// The generator (`AVLFG`).
#[derive(Debug, Clone)]
pub struct Lfg {
    state: [u32; STATE_LEN],
    index: u32,
}

impl Lfg {
    /// Seeds the generator like `av_lfg_init`.
    pub fn new(seed: u32) -> Self {
        let mut state = [0_u32; STATE_LEN];
        // `tmp` is reused as in C: after the first round bytes 5 to 15 still hold the previous digest
        let mut tmp = [0_u8; 16];
        for i in (8..STATE_LEN).step_by(4) {
            tmp[..4].copy_from_slice(&seed.to_le_bytes());
            tmp[4] = u8::try_from(i).unwrap_or(0);
            tmp = md5::digest(&tmp);
            let digest = tmp;
            for (slot, bytes) in state.iter_mut().skip(i).zip(digest.chunks_exact(4)) {
                let mut word = [0_u8; 4];
                word.copy_from_slice(bytes);
                *slot = u32::from_le_bytes(word);
            }
        }
        Self { state, index: 0 }
    }

    /// Seeds the generator from bytes like `av_lfg_init_from_data`: a CRC-32 (`AV_CRC_32_IEEE`, start value 1) of each of 64 segments of `data`.
    pub fn from_data(data: &[u8]) -> Self {
        let mut state = [0_u32; STATE_LEN];
        let table = crc_table();
        let mut crc = 1_u32;
        let mut beg = 0_usize;
        let length = data.len().min(u32::MAX as usize / 128);
        for (segment, slot) in state.iter_mut().enumerate() {
            let end = (segment + 1) * length / STATE_LEN;
            if let Some(part) = data.get(beg..end) {
                crc = crc32_update(&table, crc, part);
            }
            *slot = crc;
            beg = end;
        }
        Self { state, index: 0 }
    }

    /// The next 32-bit number (`av_lfg_get`).
    pub fn get(&mut self) -> u32 {
        let at = |i: u32| (i & 63) as usize;
        let a = self
            .state
            .get(at(self.index.wrapping_sub(24)))
            .copied()
            .unwrap_or(0)
            .wrapping_add(self.state.get(at(self.index.wrapping_sub(55))).copied().unwrap_or(0));
        if let Some(slot) = self.state.get_mut(at(self.index)) {
            *slot = a;
        }
        self.index = self.index.wrapping_add(1);
        a
    }
}

/// The table of `av_crc_init` for `AV_CRC_32_IEEE` (big-endian bit order, polynomial 0x04c11db7): FFmpeg keeps the
/// register byte-swapped, so the table entries are byte-swapped too.
fn crc_table() -> [u32; 256] {
    let mut table = [0_u32; 256];
    for (i, entry) in table.iter_mut().enumerate() {
        let mut c = (i as u32) << 24;
        for _ in 0..8 {
            c = (c << 1) ^ (0x04c1_1db7 & (((c as i32) >> 31) as u32));
        }
        *entry = c.swap_bytes();
    }
    table
}

/// `av_crc(av_crc_get_table(AV_CRC_32_IEEE), crc, data)`: `crc = table[(crc & 0xff) ^ byte] ^ (crc >> 8)` per byte,
/// no final inversion, so a start value of 1 continues across calls.
fn crc32_update(table: &[u32; 256], mut crc: u32, data: &[u8]) -> u32 {
    for &byte in data {
        let index = usize::from((crc as u8) ^ byte);
        crc = table.get(index).copied().unwrap_or(0) ^ (crc >> 8);
    }
    crc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_seed_same_sequence_and_different_seed_differs() {
        let (mut a, mut b, mut c) = (Lfg::new(0), Lfg::new(0), Lfg::new(1));
        let from_a: Vec<u32> = (0..100).map(|_| a.get()).collect();
        let from_b: Vec<u32> = (0..100).map(|_| b.get()).collect();
        let from_c: Vec<u32> = (0..100).map(|_| c.get()).collect();
        assert_eq!(from_a, from_b);
        assert_ne!(from_a, from_c);
    }

    #[test]
    fn the_first_slots_are_zero_until_the_lag_reaches_seeded_state() {
        // state[0..8] stay zero after av_lfg_init, so the first outputs add seeded and zero words only
        let mut g = Lfg::new(0);
        assert_eq!(g.state[..8], [0; 8]);
        let _ = g.get();
    }

    #[test]
    fn data_seeding_is_deterministic_and_handles_short_input() {
        let a = Lfg::from_data(&[1, 2, 3]);
        let b = Lfg::from_data(&[1, 2, 3]);
        assert_eq!(a.state, b.state);
        let empty = Lfg::from_data(&[]);
        assert!(
            empty.state.iter().all(|&s| s == 1),
            "no data: every slot keeps the start crc"
        );
    }
}
