// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2005-2006 Oded Shimon ( ods15 ods15 dyndns org )
// Copyright (c) 2006-2007 Maxim Gavrilov ( maxim.gavrilov gmail com )
// Copyright (c) 2008-2013 Alex Converse <alex.converse@gmail.com>
// Copyright (c) 2005 Balatoni Denes
// Copyright (c) 2006 Loren Merritt
// Copyright (c) Stratos Contributors. Modified: scalar AAC-LC window overlap, AUD-02a.
// Derived from: jellyfin-ffmpeg/libavcodec/aac/aacdec.c @ 7250de8375a4
// Derived from: jellyfin-ffmpeg/libavcodec/aac/aacdec_dsp_template.c @ 7250de8375a4
// Derived from: jellyfin-ffmpeg/libavutil/float_dsp.c @ 7250de8375a4

use super::frame::Ics;
use crate::aac_enc::Tables;
use crate::tx::Mdct;

pub(super) const LONG: usize = 1024;
const SHORT: usize = 128;
const HALF: usize = LONG / 2;
const HALF_SHORT: usize = SHORT / 2;
const SHORT_START: usize = HALF - HALF_SHORT;
const PCM_SCALE: f32 = 32768.0;

#[derive(Clone)]
pub(super) struct Overlap {
    samples: [f32; HALF],
    sequence: u8,
    kbd: bool,
}

impl Default for Overlap {
    fn default() -> Self {
        Self {
            samples: [0.0; HALF],
            sequence: 0,
            kbd: false,
        }
    }
}

pub(super) struct Transforms {
    long: Mdct<f32>,
    short: Mdct<f32>,
}

impl Transforms {
    pub(super) fn new() -> Option<Self> {
        Some(Self {
            long: Mdct::new(LONG, true, 1.0 / (LONG as f32 * PCM_SCALE)).ok()?,
            short: Mdct::new(SHORT, true, 1.0 / (SHORT as f32 * PCM_SCALE)).ok()?,
        })
    }

    pub(super) fn synthesize(
        &mut self,
        data: &[f32],
        ics: &Ics,
        state: &mut Overlap,
        tables: &Tables,
    ) -> Option<Vec<f32>> {
        let short = ics.short();
        let mut imdct = [0.0; LONG];
        if short {
            for (dst, src) in imdct.chunks_exact_mut(SHORT).zip(data.chunks_exact(SHORT)) {
                self.short.transform(dst, src).ok()?;
            }
        } else {
            self.long.transform(&mut imdct, data).ok()?;
        }
        let mut output = vec![0.0; LONG];
        let long_overlap = matches!(state.sequence, 0 | 3) && matches!(ics.sequence, 0 | 1);
        if long_overlap {
            overlap(
                &mut output,
                &state.samples,
                imdct.get(..HALF)?,
                tables.window(false, state.kbd),
            )?;
        } else {
            output
                .get_mut(..SHORT_START)?
                .copy_from_slice(state.samples.get(..SHORT_START)?);
            overlap(
                output.get_mut(SHORT_START..SHORT_START + SHORT)?,
                state.samples.get(SHORT_START..)?,
                imdct.get(..HALF_SHORT)?,
                tables.window(true, state.kbd),
            )?;
            if !short {
                output
                    .get_mut(SHORT_START + SHORT..)?
                    .copy_from_slice(imdct.get(HALF_SHORT..HALF)?);
            }
        }
        if short {
            let mut middle = [0.0; SHORT];
            let window = tables.window(true, ics.kbd);
            for index in 1..8 {
                let splice = (index - 1) * SHORT + HALF_SHORT;
                overlap(
                    &mut middle,
                    imdct.get(splice..splice + HALF_SHORT)?,
                    imdct.get(splice + HALF_SHORT..splice + SHORT)?,
                    window,
                )?;
                match index {
                    1..=3 => {
                        let offset = SHORT_START + index * SHORT;
                        output.get_mut(offset..offset + SHORT)?.copy_from_slice(&middle);
                    }
                    4 => {
                        output
                            .get_mut(LONG - HALF_SHORT..)?
                            .copy_from_slice(middle.get(..HALF_SHORT)?);
                        state
                            .samples
                            .get_mut(..HALF_SHORT)?
                            .copy_from_slice(middle.get(HALF_SHORT..)?);
                    }
                    _ => {
                        let offset = HALF_SHORT + (index - 5) * SHORT;
                        state.samples.get_mut(offset..offset + SHORT)?.copy_from_slice(&middle);
                    }
                }
            }
            state
                .samples
                .get_mut(SHORT_START..)?
                .copy_from_slice(imdct.get(LONG - HALF_SHORT..)?);
        } else if ics.sequence == 1 {
            state
                .samples
                .get_mut(..SHORT_START)?
                .copy_from_slice(imdct.get(HALF..LONG - HALF_SHORT)?);
            state
                .samples
                .get_mut(SHORT_START..)?
                .copy_from_slice(imdct.get(LONG - HALF_SHORT..)?);
        } else {
            state.samples.copy_from_slice(imdct.get(HALF..)?);
        }
        state.sequence = ics.sequence;
        state.kbd = ics.kbd;
        Some(output)
    }
}

fn overlap(out: &mut [f32], left: &[f32], right: &[f32], window: &[f32]) -> Option<()> {
    let n = left.len();
    let (begin, end) = out.split_at_mut_checked(n)?;
    let (w1, w2) = window.split_at_checked(n)?;
    for (((a, b), (&x, &y)), (&wi, &wj)) in begin
        .iter_mut()
        .zip(end.iter_mut().rev())
        .zip(left.iter().zip(right.iter().rev()))
        .zip(w1.iter().zip(w2.iter().rev()))
    {
        *a = x * wj - y * wi;
        *b = x * wi + y * wj;
    }
    Some(())
}
