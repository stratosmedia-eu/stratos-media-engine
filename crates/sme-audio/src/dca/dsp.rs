// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2016 foo86
// copyright (c) 2008 Michael Niedermayer <michaelni@gmx.at>
// Copyright (c) Stratos Contributors. Modified: ported to Rust (float C paths only), 2026-11-06.
// Derived from: ffmpeg/libavcodec/dcadsp.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/synth_filter.c @ 1041abdc962f
//! The float synthesis of the DTS core: the 32-band polyphase QMF (`sub_qmf32_float_c`, `synth_filter_float`) and the
//! LFE interpolation (`lfe_fir_float_c`). Only FFmpeg's portable C code is ported; the arithmetic is single precision
//! in FFmpeg's order, so the output matches the build run with `-cpuflags 0`.

use super::DcaError;
use super::store::Store;
use crate::tx::Mdct;

/// Length of the polyphase window.
const WINDOW: usize = 512;
/// Samples in the filter history buffer `hist1` (`DCADSPData::u.flt.hist1` holds 1024 for the 64-band filter).
const HIST1: usize = 1024;

/// The FIR history of one channel (`DCADSPData`).
#[derive(Debug, Clone)]
pub(crate) struct ChannelHistory {
    hist1: Vec<f32>,
    hist2: [f32; 64],
    offset: usize,
}

impl Default for ChannelHistory {
    fn default() -> Self {
        Self {
            hist1: vec![0.0; HIST1],
            hist2: [0.0; 64],
            offset: 0,
        }
    }
}

impl ChannelHistory {
    /// `erase_dsp_history` for this channel.
    pub(crate) fn clear(&mut self) {
        self.hist1.fill(0.0);
        self.hist2 = [0.0; 64];
        self.offset = 0;
    }
}

/// The inverse MDCT of 32 points the synthesis uses (`av_tx_init(.., AV_TX_FLOAT_MDCT, 1, 32, &scale = 1.0f, 0)`).
pub(crate) fn imdct32() -> Result<Mdct<f32>, DcaError> {
    Mdct::new(32, true, 1.0).map_err(|_| DcaError::new("the 32-point inverse MDCT"))
}

/// `synth_filter_float`: one subband sample vector in, 32 PCM samples out.
fn synth_filter_float(
    imdct: &mut Mdct<f32>,
    history: &mut ChannelHistory,
    window: &[f32],
    out: &mut [f32],
    input: &[f32; 32],
    scale: f32,
) -> Result<(), DcaError> {
    let offset = history.offset;
    let fail = || DcaError::new("the synthesis filter ran out of bounds");
    let target = history.hist1.get_mut(offset..offset + 32).ok_or_else(fail)?;
    imdct.transform(target, input).map_err(|_| fail())?;

    let hist1 = &history.hist1;
    let buf = |index: usize| hist1.get(index).copied().unwrap_or(0.0);
    let win = |index: usize| window.get(index).copied().unwrap_or(0.0);
    for i in 0..16 {
        let mut a = history.hist2.get(i).copied().unwrap_or(0.0);
        let mut b = history.hist2.get(i + 16).copied().unwrap_or(0.0);
        let mut c = 0.0f32;
        let mut d = 0.0f32;
        let mut j = 0;
        while j < WINDOW - offset {
            a += win(i + j) * -buf(offset + 15 - i + j);
            b += win(i + j + 16) * buf(offset + i + j);
            c += win(i + j + 32) * buf(offset + 16 + i + j);
            d += win(i + j + 48) * buf(offset + 31 - i + j);
            j += 64;
        }
        while j < WINDOW {
            a += win(i + j) * -buf(offset + 15 - i + j - WINDOW);
            b += win(i + j + 16) * buf(offset + i + j - WINDOW);
            c += win(i + j + 32) * buf(offset + 16 + i + j - WINDOW);
            d += win(i + j + 48) * buf(offset + 31 - i + j - WINDOW);
            j += 64;
        }
        *out.get_mut(i).ok_or_else(fail)? = a * scale;
        *out.get_mut(i + 16).ok_or_else(fail)? = b * scale;
        *history.hist2.get_mut(i).ok_or_else(fail)? = c;
        *history.hist2.get_mut(i + 16).ok_or_else(fail)? = d;
    }
    history.offset = (offset + WINDOW - 32) & (WINDOW - 1);
    Ok(())
}

/// `sub_qmf32_float_c`: filters `npcmblocks` blocks of 32 subband samples of channel `ch` into `pcm`.
pub(crate) fn sub_qmf32_float(
    imdct: &mut Mdct<f32>,
    history: &mut ChannelHistory,
    pcm: &mut [f32],
    store: &Store,
    ch: usize,
    window: &[f32],
    npcmblocks: usize,
) -> Result<(), DcaError> {
    // `1.0f / (1 << 17)`: the subband samples are 23-bit integers.
    let scale = 1.0f32 / (1 << 17) as f32;
    let mut input = [0.0f32; 32];
    for j in 0..npcmblocks {
        for (i, slot) in input.iter_mut().enumerate() {
            let sample = store.get(ch, i, j as isize) as f32;
            // `(i - 1) & 2`: the odd-numbered pairs of subbands are spectrally inverted.
            *slot = if (i as i32 - 1) & 2 != 0 { -sample } else { sample };
        }
        let block = pcm
            .get_mut(j * 32..j * 32 + 32)
            .ok_or(DcaError::new("a short output buffer"))?;
        synth_filter_float(imdct, history, window, block, &input, scale)?;
    }
    Ok(())
}

/// `lfe_fir_float_c`: interpolates decimated LFE samples. `lfe` is the sample store with the decoder's history in front
/// and `first` the index of the sample FFmpeg's pointer starts at (`s->lfe_samples + DCA_LFE_HISTORY`).
pub(crate) fn lfe_fir_float(
    pcm: &mut [f32],
    lfe: &[i32],
    first: usize,
    coefficients: &[f32],
    npcmblocks: usize,
    dec_select: usize,
) -> Result<(), DcaError> {
    let factor = 64usize << dec_select;
    let ncoeffs = 8usize >> dec_select;
    let nlfesamples = npcmblocks >> (dec_select + 1);
    let fail = || DcaError::new("the LFE filter ran out of bounds");
    let coefficient = |index: usize| coefficients.get(index).copied().ok_or_else(fail);
    for i in 0..nlfesamples {
        for j in 0..factor / 2 {
            let mut a = 0.0f32;
            let mut b = 0.0f32;
            for k in 0..ncoeffs {
                let sample = lfe
                    .get((first + i).checked_sub(k).ok_or_else(fail)?)
                    .copied()
                    .ok_or_else(fail)? as f32;
                a += coefficient(j * ncoeffs + k)? * sample;
                b += coefficient(255 - j * ncoeffs - k)? * sample;
            }
            *pcm.get_mut(i * factor + j).ok_or_else(fail)? = a;
            *pcm.get_mut(i * factor + factor / 2 + j).ok_or_else(fail)? = b;
        }
    }
    Ok(())
}
