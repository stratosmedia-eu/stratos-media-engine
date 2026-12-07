// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.
//! AC3-03: writes small synthetic E-AC-3 streams that use what FFmpeg's `eac3` encoder never writes: adaptive hybrid
//! transform (AHT) with every gain adaptive quantisation mode, spectral extension (SPX), block switching, dither and
//! fast gain syntax, delta bit allocation and the three SNR offset strategies. The mantissas are random; the frames are
//! valid syntax (the exponents stay in range, the bit allocation is computed with the crate's own, FFmpeg-checked
//! routines). The reference decoder's output for each stream is the golden.
//!
//! Usage: `cargo run -q -p sme-media --example eac3_synth -- <output directory>`
use sme_media::ac3::bit_alloc::{BitAllocParameters, DeltaAllocation, calc_mask, calc_psd};
use sme_media::ac3::dec_data::{DEFAULT_SPX_BAND_STRUCT, HEBAP_TAB, QUANTIZATION_TAB};
use sme_media::ac3::defs::DeltaStrategy;
use sme_media::ac3::dsp::bit_alloc_calc_bap;
use sme_media::ac3::eac3_data::{BITS_VS_HEBAP, FRM_EXPSTR};
use sme_media::ac3::tab::{
    BAP_TAB, DB_PER_BIT_TAB, FAST_DECAY_TAB, FAST_GAIN_TAB, FLOOR_TAB, SLOW_DECAY_TAB, SLOW_GAIN_TAB,
};
use std::path::PathBuf;

/// Most bytes of an E-AC-3 frame (`frmsiz` is 11 bits of 16-bit words).
const MAX_FRAME_BYTES: usize = 4096;
/// Bins per channel.
const COEFS: usize = 256;

/// Deterministic generator (xorshift64*), so the streams are the same on every run.
#[derive(Clone)]
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// A value in `0..n`.
    fn below(&mut self, n: u32) -> u32 {
        u32::try_from((self.next() >> 33) % u64::from(n)).unwrap_or(0)
    }

    fn chance(&mut self, percent: u32) -> bool {
        self.below(100) < percent
    }
}

/// Writes bits MSB first.
#[derive(Default)]
struct Bits {
    bytes: Vec<u8>,
    len: usize,
}

impl Bits {
    fn put(&mut self, count: u32, value: u32) {
        for i in (0..count).rev() {
            if self.len % 8 == 0 {
                self.bytes.push(0);
            }
            if (value >> i) & 1 != 0
                && let Some(last) = self.bytes.last_mut()
            {
                *last |= 0x80 >> (self.len % 8);
            }
            self.len += 1;
        }
    }

    /// Overwrites `count` bits at bit `pos`.
    fn patch(&mut self, pos: usize, count: u32, value: u32) {
        for i in 0..count as usize {
            let bit = (value >> (count as usize - 1 - i)) & 1 != 0;
            let at = pos + i;
            if let Some(byte) = self.bytes.get_mut(at / 8) {
                let mask = 0x80 >> (at % 8);
                if bit {
                    *byte |= mask;
                } else {
                    *byte &= !mask;
                }
            }
        }
    }
}

#[derive(Clone, Copy)]
struct Spx {
    /// `spxstrtf` (copy start), 0 to 3.
    copy_start: u32,
    /// `spxbegf`, 0 to 7.
    begin: u32,
    /// `spxendf`, 0 to 7.
    end: u32,
    /// Send attenuation codes.
    atten: bool,
    /// Send a band structure instead of the default.
    band_struct: bool,
}

#[derive(Clone, Copy)]
struct Cfg {
    name: &'static str,
    /// Audio coding mode: 1 (mono), 2 (stereo) or 7 (3/2).
    acmod: u32,
    lfe: bool,
    /// Channels that may use AHT do (most of them).
    aht: bool,
    gaq_mode: u32,
    spx: Option<Spx>,
    /// Exponent strategies from the frame-level table instead of per block.
    lut_exp: bool,
    snr_strategy: u32,
    /// Bit allocation parameters in the blocks.
    ba_syntax: bool,
    fast_gain_syntax: bool,
    dba: bool,
    block_switch: bool,
    dither_syntax: bool,
    frames: usize,
    seed: u64,
    /// A dependent frame with this custom channel map (`chanmap`), else an independent frame.
    chanmap: Option<u32>,
}

impl Cfg {
    const BASE: Self = Self {
        name: "",
        acmod: 2,
        lfe: false,
        aht: false,
        gaq_mode: 0,
        spx: None,
        lut_exp: false,
        snr_strategy: 2,
        ba_syntax: true,
        fast_gain_syntax: false,
        dba: false,
        block_switch: false,
        dither_syntax: true,
        frames: 3,
        seed: 1,
        chanmap: None,
    };

    fn fbw(&self) -> usize {
        match self.acmod {
            1 => 1,
            2 => 2,
            _ => 5,
        }
    }
}

const SPX_A: Spx = Spx {
    copy_start: 1,
    begin: 1,
    end: 4,
    atten: false,
    band_struct: false,
};

fn configs() -> Vec<Cfg> {
    let b = Cfg::BASE;
    vec![
        Cfg {
            name: "aht_mono_gaq0",
            acmod: 1,
            aht: true,
            gaq_mode: 0,
            seed: 11,
            ..b
        },
        Cfg {
            name: "aht_st_gaq1",
            acmod: 2,
            aht: true,
            gaq_mode: 1,
            seed: 12,
            ..b
        },
        Cfg {
            name: "aht_st_gaq2_lut",
            acmod: 2,
            aht: true,
            gaq_mode: 2,
            lut_exp: true,
            seed: 13,
            ..b
        },
        Cfg {
            name: "aht_51_gaq3",
            acmod: 7,
            lfe: true,
            aht: true,
            gaq_mode: 3,
            seed: 14,
            ..b
        },
        Cfg {
            name: "aht_51_gaq3_lut",
            acmod: 7,
            lfe: true,
            aht: true,
            gaq_mode: 3,
            lut_exp: true,
            snr_strategy: 1,
            seed: 15,
            ..b
        },
        Cfg {
            name: "spx_mono",
            acmod: 1,
            spx: Some(SPX_A),
            seed: 21,
            ..b
        },
        Cfg {
            name: "spx_st_atten",
            acmod: 2,
            spx: Some(Spx {
                atten: true,
                band_struct: true,
                ..SPX_A
            }),
            seed: 22,
            ..b
        },
        Cfg {
            name: "spx_51_wide",
            acmod: 7,
            lfe: true,
            spx: Some(Spx {
                copy_start: 0,
                begin: 0,
                end: 7,
                atten: true,
                band_struct: true,
            }),
            seed: 23,
            ..b
        },
        Cfg {
            name: "spx_st_late",
            acmod: 2,
            spx: Some(Spx {
                copy_start: 3,
                begin: 5,
                end: 6,
                atten: false,
                band_struct: false,
            }),
            snr_strategy: 0,
            seed: 24,
            ..b
        },
        Cfg {
            name: "spx_aht_st",
            acmod: 2,
            aht: true,
            gaq_mode: 3,
            spx: Some(Spx { atten: true, ..SPX_A }),
            seed: 31,
            ..b
        },
        Cfg {
            name: "blksw_dba_fgain_st",
            acmod: 2,
            block_switch: true,
            dba: true,
            fast_gain_syntax: true,
            seed: 41,
            ..b
        },
        Cfg {
            name: "dep_71",
            acmod: 7,
            lfe: true,
            aht: true,
            gaq_mode: 1,
            frames: 2,
            seed: 51,
            ..b
        },
        Cfg {
            name: "dep_61",
            acmod: 7,
            lfe: true,
            frames: 2,
            seed: 52,
            ..b
        },
        Cfg {
            name: "blksw_51_nodither",
            acmod: 7,
            lfe: true,
            block_switch: true,
            dither_syntax: false,
            ba_syntax: false,
            snr_strategy: 0,
            seed: 42,
            ..b
        },
    ]
}

/// The dependent frame that follows each frame of the stream `name`: its channels and the custom channel map that says
/// where they go (a back left/right pair for 7.1, the back centre for 6.1).
fn companion(name: &str) -> Option<Cfg> {
    let b = Cfg::BASE;
    match name {
        "dep_71" => Some(Cfg {
            name: "dep_71_dependent",
            acmod: 2,
            seed: 61,
            chanmap: Some(1 << (15 - 6)),
            ..b
        }),
        "dep_61" => Some(Cfg {
            name: "dep_61_dependent",
            acmod: 1,
            seed: 62,
            chanmap: Some(1 << (15 - 7)),
            ..b
        }),
        _ => None,
    }
}

/// State of one channel while a frame is written.
#[derive(Clone)]
struct Chan {
    end: usize,
    uses_aht: bool,
    uses_spx: bool,
    strategy: [u32; 6],
    exps: [i8; COEFS + 8],
    fast_gain: i32,
    snr: i32,
    dba_mode: DeltaStrategy,
    dba: (usize, [u8; 8], [u8; 8], [u8; 8]),
}

/// The bin and band layout of spectral extension: (copy start bin, extension start bin, extension end bin, band sizes).
fn spx_layout(spx: Spx, rng_struct: &mut [u8; 17]) -> (usize, usize, usize, Vec<usize>, u32, u32) {
    let mut start_subband = spx.begin as usize + 2;
    if start_subband > 7 {
        start_subband += start_subband - 7;
    }
    let mut end_subband = spx.end as usize + 5;
    if end_subband > 7 {
        end_subband += end_subband - 7;
    }
    let dst = spx.copy_start as usize * 12 + 25;
    let src = start_subband * 12 + 25;
    let dend = end_subband * 12 + 25;
    let n_sub = end_subband.saturating_sub(start_subband);
    let mut sizes = vec![12_usize];
    for subbnd in 1..n_sub {
        if rng_struct[start_subband + subbnd] != 0 {
            *sizes.last_mut().unwrap_or(&mut 0) += 12;
        } else {
            sizes.push(12);
        }
    }
    (
        dst,
        src,
        dend,
        sizes,
        u32::try_from(start_subband).unwrap_or(0),
        u32::try_from(end_subband).unwrap_or(0),
    )
}

fn write_frame(cfg: &Cfg, rng: &mut Rng, csnr6: u32) -> Option<Vec<u8>> {
    let fbw = cfg.fbw();
    let channels = fbw + usize::from(cfg.lfe);
    let lfe_ch = fbw + 1;
    let mut w = Bits::default();

    // bit stream information
    w.put(16, 0x0B77);
    w.put(2, u32::from(cfg.chanmap.is_some())); // independent or dependent substream
    w.put(3, 0);
    w.put(11, 0); // frmsiz, patched at the end
    w.put(2, 0); // 48 kHz
    w.put(2, 3); // six blocks
    w.put(3, cfg.acmod);
    w.put(1, u32::from(cfg.lfe));
    w.put(5, 16);
    w.put(5, 27); // dialogue normalisation
    w.put(1, 0); // compre
    if let Some(map) = cfg.chanmap {
        w.put(1, 1); // chanmape
        w.put(16, map);
    }
    w.put(1, 0); // mixmdate
    w.put(1, 0); // infomdate
    w.put(1, 0); // addbsie

    // spectral extension geometry
    let mut band_struct = DEFAULT_SPX_BAND_STRUCT;
    let mut spx_bits = Vec::new();
    if let Some(spx) = cfg.spx
        && spx.band_struct
    {
        // sent structure: random merges
        let (_, _, _, _, start_sub, end_sub) = spx_layout(spx, &mut band_struct);
        for subbnd in 0..(end_sub - start_sub).saturating_sub(1) as usize {
            let v = u8::from(rng.chance(40));
            band_struct[start_sub as usize + 1 + subbnd] = v;
            spx_bits.push(v);
        }
    }
    let layout = cfg.spx.map(|s| spx_layout(s, &mut band_struct));

    // audio frame
    let ac3_exp = !cfg.lut_exp;
    let ahte = cfg.aht;
    w.put(1, u32::from(ac3_exp));
    w.put(1, u32::from(ahte));
    w.put(2, cfg.snr_strategy);
    w.put(1, 0); // transient pre-noise processing
    w.put(1, u32::from(cfg.block_switch));
    w.put(1, u32::from(cfg.dither_syntax));
    w.put(1, u32::from(cfg.ba_syntax));
    w.put(1, u32::from(cfg.fast_gain_syntax));
    w.put(1, u32::from(cfg.dba));
    w.put(1, 0); // skip syntax
    w.put(1, u32::from(cfg.spx.is_some_and(|s| s.atten)));

    // coupling is never used: strategy exists in block 0 (implicit) with cplinu 0, later blocks reuse
    if cfg.acmod > 1 {
        for _ in 0..6 {
            w.put(1, 0); // cplinu of block 0, then no new strategy in blocks 1 to 5
        }
    }

    // channels
    let mut chans: Vec<Chan> = (0..=channels)
        .map(|_| Chan {
            end: 0,
            uses_aht: false,
            uses_spx: false,
            strategy: [0; 6],
            exps: [0; COEFS + 8],
            fast_gain: 0,
            snr: 0,
            dba_mode: DeltaStrategy::None,
            dba: (0, [0; 8], [0; 8], [0; 8]),
        })
        .collect();
    for (ch, c) in chans.iter_mut().enumerate().skip(1) {
        c.uses_spx = cfg.spx.is_some() && ch <= fbw && (fbw == 1 || ch == 1 || rng.chance(80));
        c.uses_aht = cfg.aht && rng.chance(80);
        c.end = if ch == lfe_ch {
            7
        } else if c.uses_spx {
            layout.as_ref().map_or(0, |l| l.1)
        } else {
            73 + 3 * (20 + rng.below(40) as usize)
        };
        if ch == lfe_ch {
            c.strategy = [1, 0, 0, 0, 0, 0];
            for blk in 1..6 {
                c.strategy[blk] = if c.uses_aht { 0 } else { rng.below(2) };
            }
        } else if cfg.lut_exp {
            let code = if c.uses_aht { 0 } else { rng.below(32) as usize };
            for (slot, &row) in c.strategy.iter_mut().zip(&FRM_EXPSTR[code]) {
                *slot = u32::from(row);
            }
        } else {
            c.strategy[0] = 1 + rng.below(3);
            for blk in 1..6 {
                c.strategy[blk] = if c.uses_aht || rng.chance(50) {
                    0
                } else {
                    1 + rng.below(3)
                };
            }
        }
    }
    // exponent strategy data
    if ac3_exp {
        for blk in 0..6 {
            for c in chans.iter().skip(1).take(fbw) {
                w.put(2, c.strategy[blk]);
            }
        }
    } else {
        for ch in chans.iter().skip(1).take(fbw) {
            let code = FRM_EXPSTR
                .iter()
                .position(|row| row.iter().zip(&ch.strategy).all(|(&a, &b)| u32::from(a) == b))
                .unwrap_or(0);
            w.put(5, u32::try_from(code).unwrap_or(0));
        }
    }
    if cfg.lfe {
        for blk in 0..6 {
            w.put(1, chans[lfe_ch].strategy[blk]);
        }
    }
    if cfg.chanmap.is_none() {
        w.put(5 * u32::try_from(fbw).unwrap_or(0), 0); // converter exponent strategies
    }
    if ahte {
        for c in chans.iter_mut().skip(1).take(channels) {
            if c.strategy.iter().skip(1).all(|&strategy| strategy == 0) {
                w.put(1, u32::from(c.uses_aht));
            } else {
                c.uses_aht = false;
            }
        }
    } else {
        for c in &mut chans {
            c.uses_aht = false;
        }
    }
    let frame_fsnr = rng.below(16);
    if cfg.snr_strategy == 0 {
        w.put(6, csnr6);
        w.put(4, frame_fsnr);
        let snr = ((i32::try_from(csnr6).unwrap_or(0) - 15) * 16 + i32::try_from(frame_fsnr).unwrap_or(0)) * 4;
        for c in &mut chans {
            c.snr = snr;
        }
    }
    if cfg.spx.is_some_and(|s| s.atten) {
        for _ in 1..=fbw {
            if rng.chance(70) {
                w.put(1, 1);
                w.put(5, rng.below(32));
            } else {
                w.put(1, 0);
            }
        }
    }
    w.put(1, 0); // block start info

    // blocks
    let mut params = BitAllocParameters {
        sr_code: 0,
        sr_shift: 0,
        slow_gain: i32::from(SLOW_GAIN_TAB[1]),
        slow_decay: i32::from(SLOW_DECAY_TAB[2]),
        fast_decay: i32::from(FAST_DECAY_TAB[1]),
        db_per_bit: i32::from(DB_PER_BIT_TAB[2]),
        floor: i32::from(FLOOR_TAB[7]),
        ..BitAllocParameters::default()
    };
    let mut aht_baps: Vec<[u8; COEFS]> = vec![[0; COEFS]; channels + 1];
    let mut spx_blend_first = vec![true; fbw + 1];
    for blk in 0..6 {
        if cfg.block_switch {
            for _ in 1..=fbw {
                w.put(1, rng.below(2));
            }
        }
        if cfg.dither_syntax {
            for _ in 1..=fbw {
                w.put(1, rng.below(2));
            }
        }
        w.put(1, 0); // dynamic range
        // spectral extension strategy and coordinates
        if let (Some(spx), Some(l)) = (cfg.spx, layout.as_ref()) {
            if blk == 0 {
                w.put(1, 1);
                if cfg.acmod != 1 {
                    for c in chans.iter().skip(1).take(fbw) {
                        w.put(1, u32::from(c.uses_spx));
                    }
                }
                w.put(2, spx.copy_start);
                w.put(3, spx.begin);
                w.put(3, spx.end);
                w.put(1, u32::from(spx.band_struct));
                for &v in &spx_bits {
                    w.put(1, u32::from(v));
                }
            } else {
                w.put(1, 0); // reuse the strategy
            }
            for ch in 1..=fbw {
                if !chans[ch].uses_spx {
                    continue;
                }
                if !spx_blend_first[ch] {
                    let new = rng.chance(40);
                    w.put(1, u32::from(new));
                    if !new {
                        continue;
                    }
                }
                spx_blend_first[ch] = false;
                w.put(5, rng.below(32));
                w.put(2, rng.below(4));
                for _ in 0..l.3.len() {
                    w.put(4, rng.below(16));
                    w.put(2, rng.below(4));
                }
            }
        } else {
            // no spectral extension: spxinu 0 in block 0, no new strategy in the later blocks
            w.put(1, 0);
        }
        if cfg.acmod == 2 {
            let bands = if cfg.spx.is_some() && layout.as_ref().is_some_and(|l| l.1 <= 61) {
                3
            } else {
                4
            };
            if blk == 0 {
                for _ in 0..bands {
                    w.put(1, rng.below(2));
                }
            } else if rng.chance(50) {
                w.put(1, 1);
                for _ in 0..bands {
                    w.put(1, rng.below(2));
                }
            } else {
                w.put(1, 0);
            }
        }
        // channel bandwidth
        for c in chans.iter().skip(1).take(fbw) {
            if c.strategy[blk] != 0 && !c.uses_spx {
                w.put(6, u32::try_from((c.end - 73) / 3).unwrap_or(0));
            }
        }
        // exponents
        for (ch, c) in chans.iter_mut().enumerate().skip(1).take(channels) {
            let strat = c.strategy[blk];
            if strat == 0 {
                continue;
            }
            let end = c.end;
            // bins per exponent, and the number of groups of three exponents
            let group_size = if ch == lfe_ch { 1 } else { [1, 2, 4][strat as usize - 1] };
            let ngrps = if ch == lfe_ch {
                2
            } else {
                (end + 3 * group_size - 4) / (3 * group_size)
            };
            let abs = 4 + rng.below(10);
            w.put(4, abs);
            let mut prev = i32::try_from(abs).unwrap_or(0);
            c.exps[0] = prev as i8;
            let mut j = 1;
            for _ in 0..ngrps {
                let mut codes = [0_u32; 3];
                for code in &mut codes {
                    let candidates: Vec<i32> = (0..5).filter(|d| (0..=24).contains(&(prev + d - 2))).collect();
                    let d = candidates[rng.below(u32::try_from(candidates.len()).unwrap_or(1)) as usize];
                    prev += d - 2;
                    *code = u32::try_from(d).unwrap_or(2);
                    for _ in 0..group_size {
                        if let Some(e) = c.exps.get_mut(j) {
                            *e = prev as i8;
                        }
                        j += 1;
                    }
                }
                w.put(7, codes[0] * 25 + codes[1] * 5 + codes[2]);
            }
            if ch != lfe_ch {
                w.put(2, rng.below(4)); // gain range
            }
        }
        // bit allocation parameters
        if cfg.ba_syntax {
            let new = blk == 0 || rng.chance(25);
            w.put(1, u32::from(new));
            if new {
                let (sd, fd, sg, db, fl) = (
                    rng.below(4),
                    rng.below(4),
                    rng.below(4),
                    1 + rng.below(3),
                    3 + rng.below(4),
                );
                w.put(2, sd);
                w.put(2, fd);
                w.put(2, sg);
                w.put(2, db);
                w.put(3, fl);
                params.slow_decay = i32::from(SLOW_DECAY_TAB[sd as usize]);
                params.fast_decay = i32::from(FAST_DECAY_TAB[fd as usize]);
                params.slow_gain = i32::from(SLOW_GAIN_TAB[sg as usize]);
                params.db_per_bit = i32::from(DB_PER_BIT_TAB[db as usize]);
                params.floor = i32::from(FLOOR_TAB[fl as usize]);
            }
        }
        // SNR offsets
        if blk == 0 && cfg.snr_strategy != 0 {
            w.put(1, 1);
            w.put(6, csnr6);
            let base = (i32::try_from(csnr6).unwrap_or(0) - 15) * 16;
            let mut snr = 0;
            for (ch, c) in chans.iter_mut().enumerate().skip(1).take(channels) {
                if ch == 1 || cfg.snr_strategy == 2 {
                    let f = rng.below(16);
                    w.put(4, f);
                    snr = (base + i32::try_from(f).unwrap_or(0)) * 4;
                }
                c.snr = snr;
            }
        }
        // fast gain
        if blk == 0 {
            for c in &mut chans {
                c.fast_gain = i32::from(FAST_GAIN_TAB[4]);
            }
        }
        if cfg.fast_gain_syntax {
            let new = rng.chance(60);
            w.put(1, u32::from(new));
            if new {
                for c in chans.iter_mut().skip(1).take(channels) {
                    let g = rng.below(8);
                    w.put(3, g);
                    c.fast_gain = i32::from(FAST_GAIN_TAB[g as usize]);
                }
            }
        }
        if cfg.chanmap.is_none() {
            w.put(1, 0); // converter snr offset
        }
        // delta bit allocation
        if blk == 0 {
            for c in &mut chans {
                c.dba_mode = DeltaStrategy::None;
            }
        }
        if cfg.dba {
            let present = rng.chance(60);
            w.put(1, u32::from(present));
            if present {
                let mut modes = vec![0_u32; fbw + 1];
                for m in modes.iter_mut().skip(1) {
                    *m = if rng.chance(50) { 1 } else { 2 };
                    w.put(2, *m);
                }
                for ch in 1..=fbw {
                    if modes[ch] == 1 {
                        let nseg = 1 + rng.below(2);
                        w.put(3, nseg - 1);
                        let c = &mut chans[ch];
                        c.dba.0 = nseg as usize;
                        for seg in 0..nseg as usize {
                            let (o, l, v) = (rng.below(4), 1 + rng.below(3), rng.below(8));
                            w.put(5, o);
                            w.put(4, l);
                            w.put(3, v);
                            c.dba.1[seg] = o as u8;
                            c.dba.2[seg] = l as u8;
                            c.dba.3[seg] = v as u8;
                        }
                        c.dba_mode = DeltaStrategy::New;
                    } else {
                        chans[ch].dba_mode = DeltaStrategy::None;
                    }
                }
            }
        }
        // bit allocation and mantissas
        let mut g1 = 0;
        let mut g2 = 0;
        let mut g4 = 0;
        for ch in 1..=channels {
            let c = &chans[ch];
            let mut psd = [0_i16; COEFS];
            let mut band_psd = [0_i16; 50];
            let mut mask = [0_i16; 50];
            calc_psd(&c.exps, 0, c.end, &mut psd, &mut band_psd).ok()?;
            let dba = DeltaAllocation {
                mode: c.dba_mode,
                segments: c.dba.0,
                offsets: &c.dba.1,
                lengths: &c.dba.2,
                values: &c.dba.3,
            };
            calc_mask(&params, &band_psd, 0..c.end, c.fast_gain, ch == lfe_ch, &dba, &mut mask).ok()?;
            let mut bap = [0_u8; COEFS];
            let tab = if c.uses_aht { &HEBAP_TAB } else { &BAP_TAB };
            if c.uses_aht && blk > 0 {
                bap = aht_baps[ch];
            } else {
                bit_alloc_calc_bap(&mask, &psd, 0..c.end, c.snr, params.floor, tab, &mut bap).ok()?;
            }
            if c.uses_aht {
                if blk == 0 {
                    aht_baps[ch] = bap;
                    write_aht(&mut w, rng, cfg.gaq_mode, &bap[..c.end]);
                }
                continue;
            }
            for &b in &bap[..c.end] {
                match b {
                    0 => {}
                    1 => {
                        if g1 == 0 {
                            w.put(5, rng.below(27));
                            g1 = 2;
                        } else {
                            g1 -= 1;
                        }
                    }
                    2 => {
                        if g2 == 0 {
                            w.put(7, rng.below(125));
                            g2 = 2;
                        } else {
                            g2 -= 1;
                        }
                    }
                    3 => w.put(3, rng.below(7)),
                    4 => {
                        if g4 == 0 {
                            w.put(7, rng.below(121));
                            g4 = 1;
                        } else {
                            g4 = 0;
                        }
                    }
                    5 => w.put(4, rng.below(15)),
                    _ => {
                        let bits = u32::from(QUANTIZATION_TAB[usize::from(b.min(15))]);
                        w.put(bits, rng.below(1 << bits.min(31)));
                    }
                }
            }
        }
    }
    // pad to whole 16-bit words and add the (unchecked) CRC word
    let mut bytes = w.bytes.clone();
    bytes.resize(bytes.len().div_ceil(2) * 2 + 2, 0);
    if bytes.len() > MAX_FRAME_BYTES {
        return None;
    }
    let words = bytes.len() / 2;
    w.bytes = bytes;
    w.patch(21, 11, u32::try_from(words - 1).unwrap_or(0));
    Some(w.bytes)
}

/// Writes the AHT mantissas of one channel's six blocks (the first block of the frame carries all of them).
fn write_aht(w: &mut Bits, rng: &mut Rng, gaq_mode: u32, hebaps: &[u8]) {
    w.put(2, gaq_mode);
    let end_bap = if gaq_mode < 2 { 12 } else { 17 };
    let mut gains = Vec::new();
    if gaq_mode == 1 || gaq_mode == 2 {
        for &h in hebaps {
            if h > 7 && h < end_bap {
                let g = rng.below(2);
                w.put(1, g);
                gains.push(g << (gaq_mode - 1));
            }
        }
    } else if gaq_mode == 3 {
        let mut gc = 2;
        for &h in hebaps {
            if h > 7 && h < 17 {
                gc += 1;
                if gc == 3 {
                    let code = rng.below(27);
                    w.put(5, code);
                    gains.extend([code / 9, (code % 9) / 3, (code % 9) % 3]);
                    gc = 0;
                }
            }
        }
    }
    let mut gs = 0;
    for &h in hebaps {
        let bits = u32::from(BITS_VS_HEBAP[usize::from(h)]);
        if h == 0 {
            continue;
        }
        if h < 8 {
            w.put(bits, rng.below(1 << bits));
            continue;
        }
        let log_gain = if gaq_mode != 0 && h < end_bap {
            gs += 1;
            gains[gs - 1]
        } else {
            0
        };
        let gbits = bits - log_gain;
        for _ in 0..6 {
            if log_gain != 0 && rng.chance(25) {
                // the escape value (the most negative one) and a large mantissa
                w.put(gbits, 1 << (gbits - 1));
                let mbits = bits - (2 - log_gain);
                w.put(mbits, rng.below(1 << mbits));
            } else {
                // any value but the escape
                let mut v = rng.below(1 << gbits);
                if log_gain != 0 && v == 1 << (gbits - 1) {
                    v = 0;
                }
                w.put(gbits, v);
            }
        }
    }
}

fn main() -> std::io::Result<()> {
    let Some(dir) = std::env::args_os().nth(1).map(PathBuf::from) else {
        eprintln!("usage: eac3_synth <output directory>");
        std::process::exit(2);
    };
    std::fs::create_dir_all(&dir)?;
    for cfg in configs() {
        let mut rng = Rng(cfg.seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let mut stream = Vec::new();
        let dependent = companion(cfg.name);
        for _ in 0..cfg.frames {
            for frame_cfg in std::iter::once(&cfg).chain(dependent.as_ref()) {
                // the highest SNR offset that fits the frame size limit
                let mut frame = None;
                for csnr in (0..=40).rev() {
                    let mut attempt = rng.clone();
                    if let Some(f) = write_frame(frame_cfg, &mut attempt, csnr) {
                        rng = attempt;
                        frame = Some(f);
                        break;
                    }
                }
                let Some(frame) = frame else {
                    eprintln!("{}: no frame fits", frame_cfg.name);
                    std::process::exit(1);
                };
                stream.extend_from_slice(&frame);
            }
        }
        let path = dir.join(format!("eac3_synth_{}.eac3", cfg.name));
        std::fs::write(&path, &stream)?;
        println!("{} {} bytes", path.display(), stream.len());
    }
    Ok(())
}
