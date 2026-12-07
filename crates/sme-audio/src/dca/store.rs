// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.
//! The subband sample buffer of the core decoder (`subband_buffer`): per channel and subband `4 + npcmblocks`
//! samples, the first four being the ADPCM history of the previous frame. Samples are addressed relative to the first
//! sample of the frame, so the history is at -4 to -1 like FFmpeg's `subband_samples[ch][band]` pointers.

/// `DCA_ADPCM_COEFFS`: samples of history in front of a frame.
pub(crate) const HISTORY: usize = 4;
/// `DCA_CHANNELS`.
pub(crate) const CHANNELS: usize = 7;
/// `DCA_SUBBANDS`.
pub(crate) const BANDS: usize = 32;

/// The sample buffer for one frame size.
#[derive(Debug, Clone)]
pub(crate) struct Store {
    stride: usize,
    data: Vec<i32>,
}

impl Store {
    /// A zeroed buffer for frames of `npcmblocks` blocks.
    pub(crate) fn new(npcmblocks: usize) -> Self {
        let stride = HISTORY + npcmblocks;
        Self {
            stride,
            data: vec![0; CHANNELS * BANDS * stride],
        }
    }

    /// Samples per channel and band including the history.
    pub(crate) fn stride(&self) -> usize {
        self.stride
    }

    fn slot(&self, ch: usize, band: usize, k: isize) -> Option<usize> {
        if ch >= CHANNELS || band >= BANDS {
            return None;
        }
        let rel = isize::try_from(HISTORY).ok()?.checked_add(k)?;
        let rel = usize::try_from(rel).ok().filter(|&r| r < self.stride)?;
        (ch * BANDS + band).checked_mul(self.stride)?.checked_add(rel)
    }

    /// The sample `k` of a band (`k` may be -4 to -1 for the history); 0 outside the buffer.
    pub(crate) fn get(&self, ch: usize, band: usize, k: isize) -> i32 {
        self.slot(ch, band, k)
            .and_then(|at| self.data.get(at))
            .copied()
            .unwrap_or(0)
    }

    /// Sets a sample; ignored outside the buffer.
    pub(crate) fn set(&mut self, ch: usize, band: usize, k: isize, value: i32) {
        if let Some(sample) = self.slot(ch, band, k).and_then(|at| self.data.get_mut(at)) {
            *sample = value;
        }
    }

    /// Zeroes the four history samples of every band (`erase_adpcm_history`).
    pub(crate) fn erase_history(&mut self) {
        for ch in 0..CHANNELS {
            for band in 0..BANDS {
                for k in 0..HISTORY {
                    self.set(ch, band, k as isize - HISTORY as isize, 0);
                }
            }
        }
    }

    /// Zeroes a whole band including its history.
    pub(crate) fn clear_band(&mut self, ch: usize, band: usize) {
        if let Some(start) = (ch < CHANNELS && band < BANDS).then(|| (ch * BANDS + band) * self.stride) {
            if let Some(slots) = self.data.get_mut(start..start + self.stride) {
                slots.fill(0);
            }
        }
    }

    /// `AV_COPY128(samples, samples + npcmblocks)`: the last four samples of the frame become the next frame's history.
    pub(crate) fn roll_history(&mut self, ch: usize, band: usize) {
        let npcm = self.stride - HISTORY;
        for k in 0..HISTORY {
            let value = self.get(ch, band, (npcm + k) as isize - HISTORY as isize);
            self.set(ch, band, k as isize - HISTORY as isize, value);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samples_are_addressed_from_the_frame_start_with_history_in_front() {
        let mut store = Store::new(8);
        store.set(1, 2, -4, 5);
        store.set(1, 2, 7, 9);
        assert_eq!(store.get(1, 2, -4), 5);
        assert_eq!(store.get(1, 2, 7), 9);
        assert_eq!(store.get(1, 2, 8), 0);
        assert_eq!(store.get(1, 2, -5), 0);
        store.roll_history(1, 2);
        assert_eq!(store.get(1, 2, -1), 9);
        store.erase_history();
        assert_eq!(store.get(1, 2, -1), 0);
        assert_eq!(store.get(1, 2, 7), 9);
        store.clear_band(1, 2);
        assert_eq!(store.get(1, 2, 7), 0);
    }
}
