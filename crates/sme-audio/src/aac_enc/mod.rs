// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2008 Konstantin Shishkov
// Copyright (c) 2015 Rostislav Pehlivanov ( atomnuker gmail com )
// Copyright (c) 2005-2006 Oded Shimon ( ods15 ods15 dyndns org )
// Copyright (c) 2006-2007 Maxim Gavrilov ( maxim.gavrilov gmail com )
// Copyright (c) 2009 Reimar Döffinger <Reimar.Doeffinger@gmx.de>
// Copyright (c) 2012 Justin Ruggles
// Copyright (c) Stratos Contributors. Modified: ported to Rust (C path only), 2026-11-06.
// Derived from: ffmpeg/libavcodec/aacenc.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/aacenc.h @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/aacenctab.h @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/aactab.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/sinewin_tablegen.h @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/audio_frame_queue.c @ 1041abdc962f
//! The AAC-LC encoder (FFmpeg's native `aac` encoder with its defaults: the two-loop coder, the 3GPP psychoacoustic
//! model, TNS, PNS, intensity and mid/side stereo). It takes planar float PCM in FFmpeg's channel order, 1024 samples
//! per call, and returns raw AAC frames plus the AudioSpecificConfig. Only FFmpeg's portable C code paths are ported
//! (what `-cpuflags 0` runs); the output is meant to be byte-identical to them.
//!
//! The encoder takes our own PCM, never file data, so its inputs are bounded by the API: up to 1024 samples per
//! channel per call, a fixed channel count and a known sample rate. Non-finite input is refused like FFmpeg does.

mod arr;
mod bits;
mod coder;
mod is;
pub(crate) mod libm;
mod psy;
mod quant;
pub(crate) mod tables;
mod tns;

use arr::Arr;
use bits::BitWriter;
use psy::{Psy, WindowInfo};
use quant::QuantState;
use tables::{
    NUM_SWB_128, NUM_SWB_1024, SCALEFACTOR_BITS, SCALEFACTOR_CODE, SWB_OFFSET_128, SWB_OFFSET_1024, SWB_SIZE_128,
    SWB_SIZE_1024, TNS_MAX_BANDS_128, TNS_MAX_BANDS_1024,
};

use crate::tx::Mdct;
use std::collections::VecDeque;

/// `TNS_MAX_ORDER`.
pub(crate) const TNS_MAX_ORDER: usize = 20;
/// `SCALE_DIV_512`.
pub(crate) const SCALE_DIV_512: i32 = 36;
/// `SCALE_ONE_POS`.
pub(crate) const SCALE_ONE_POS: i32 = 140;
/// `SCALE_MAX_POS`.
pub(crate) const SCALE_MAX_POS: i32 = 255;
/// `SCALE_MAX_DIFF`.
pub(crate) const SCALE_MAX_DIFF: i32 = 60;
/// `SCALE_DIFF_ZERO`.
pub(crate) const SCALE_DIFF_ZERO: i32 = 60;
/// `POW_SF2_ZERO`.
pub(crate) const POW_SF2_ZERO: i32 = 200;
/// `NOISE_PRE`.
const NOISE_PRE: i32 = 256;
/// `NOISE_PRE_BITS`.
const NOISE_PRE_BITS: u32 = 9;
/// `NOISE_OFFSET`.
const NOISE_OFFSET: i32 = 90;
/// `ESC_BT`.
pub(crate) const ESC_BT: i32 = 11;
/// `RESERVED_BT`.
pub(crate) const RESERVED_BT: i32 = 12;
/// `NOISE_BT`.
pub(crate) const NOISE_BT: i32 = 13;
/// `INTENSITY_BT2`.
pub(crate) const INTENSITY_BT2: i32 = 14;
/// `INTENSITY_BT`.
pub(crate) const INTENSITY_BT: i32 = 15;
/// `ONLY_LONG_SEQUENCE`.
pub(crate) const ONLY_LONG_SEQUENCE: i32 = 0;
/// `LONG_START_SEQUENCE`.
pub(crate) const LONG_START_SEQUENCE: i32 = 1;
/// `EIGHT_SHORT_SEQUENCE`.
pub(crate) const EIGHT_SHORT_SEQUENCE: i32 = 2;
/// `LONG_STOP_SEQUENCE`.
pub(crate) const LONG_STOP_SEQUENCE: i32 = 3;
const TYPE_SCE: i32 = 0;
const TYPE_CPE: i32 = 1;
const TYPE_LFE: i32 = 3;
const TYPE_FIL: u32 = 6;
const TYPE_END: u32 = 7;
/// `CLIP_AVOIDANCE_FACTOR`.
const CLIP_AVOIDANCE_FACTOR: f32 = 0.95;
/// `LIBAVCODEC_IDENT` of the reference build (libavcodec 62.28.103): written into the stream like FFmpeg does
/// without `-bitexact`, so the output matches it byte for byte.
const LIBAVCODEC_IDENT: &str = "Lavc62.28.103";
/// Samples per frame (`frame_size`).
pub const FRAME_SIZE: usize = 1024;
/// The encoder delay in samples (`initial_padding`).
pub const INITIAL_PADDING: usize = 1024;
/// AAC sample rates from `ff_mpeg4audio_sample_rates`.
pub const SAMPLE_RATES: [u32; 13] = [
    96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000, 7350,
];

/// `FFMIN` (`a > b ? b : a`, keeping C's NaN behaviour).
pub(crate) fn ffmin(a: f32, b: f32) -> f32 {
    if a > b { b } else { a }
}

/// `FFMAX` (`a > b ? a : b`).
pub(crate) fn ffmax(a: f32, b: f32) -> f32 {
    if a > b { a } else { b }
}

/// A C float-to-int conversion as x86-64 does it (`cvttss2si`): truncation, and `INT_MIN` for NaN or out of range.
pub(crate) fn c_f2i(v: f32) -> i32 {
    if v.is_nan() || v >= 2_147_483_648.0 || v < -2_147_483_648.0 {
        i32::MIN
    } else {
        v as i32
    }
}

/// A C double-to-int conversion (`cvttsd2si`).
pub(crate) fn c_d2i(v: f64) -> i32 {
    if v.is_nan() || v >= 2_147_483_648.0 || v < -2_147_483_649.0 {
        i32::MIN
    } else {
        v as i32
    }
}

/// Why the encoder refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AacEncError {
    /// The sample rate is not an MPEG-4 rate.
    SampleRate(u32),
    /// The channel layout has no AAC configuration here.
    Layout(u64),
    /// A frame has the wrong number of planes or more than 1024 samples.
    Frame,
    /// The input contains NaN or infinities (FFmpeg: "Input contains (near) NaN/+-Inf").
    NonFinite,
    /// A value fell outside what the bitstream can carry (FFmpeg asserts here).
    Internal,
}

impl std::fmt::Display for AacEncError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SampleRate(r) => write!(f, "AAC: unsupported sample rate {r}"),
            Self::Layout(m) => write!(f, "AAC: unsupported channel layout 0x{m:x}"),
            Self::Frame => f.write_str("AAC: bad input frame"),
            Self::NonFinite => f.write_str("AAC: input contains (near) NaN/+-Inf"),
            Self::Internal => f.write_str("AAC: internal limit exceeded"),
        }
    }
}

impl std::error::Error for AacEncError {}

/// The float tables of `aac_tableinit` and the windows.
pub(crate) struct Tables {
    pow2sf_tab: [f32; 428],
    pow34sf_tab: [f32; 428],
    kbd_long: Vec<f32>,
    kbd_short: Vec<f32>,
    sine_long: Vec<f32>,
    sine_short: Vec<f32>,
}

impl Tables {
    pub(crate) fn new() -> Self {
        // 2^(i/16), double literals converted to float
        const EXP2_LUT: [f64; 16] = [
            1.0,
            1.044_273_782_427_413_8,
            1.090_507_732_665_257_7,
            1.138_788_634_756_691_6,
            1.189_207_115_002_721,
            1.241_857_812_073_484,
            1.296_839_554_651_009_6,
            1.354_255_546_936_892_7,
            std::f64::consts::SQRT_2,
            1.476_826_145_939_499_3,
            1.542_210_825_407_940_7,
            1.610_490_331_949_254_3,
            1.681_792_830_507_429,
            1.756_252_160_373_299_5,
            1.834_008_086_409_342_4,
            1.915_206_561_397_147_4,
        ];
        let mut pow2sf_tab = [0.0_f32; 428];
        let mut pow34sf_tab = [0.0_f32; 428];
        let mut t1 = 8.881_784_197_001_252e-16_f64 as f32;
        let mut t2 = 3.637_978_807_091_713e-12_f64 as f32;
        let mut t1_inc_prev = 0;
        let mut t2_inc_prev = 8;
        for (i, (p2, p34)) in pow2sf_tab.iter_mut().zip(pow34sf_tab.iter_mut()).enumerate() {
            let t1_inc_cur = 4 * (i % 4);
            let t2_inc_cur = (8 + 3 * i) % 16;
            if t1_inc_cur < t1_inc_prev {
                t1 *= 2.0;
            }
            if t2_inc_cur < t2_inc_prev {
                t2 *= 2.0;
            }
            *p2 = t1 * EXP2_LUT.get(t1_inc_cur).copied().unwrap_or(1.0) as f32;
            *p34 = t2 * EXP2_LUT.get(t2_inc_cur).copied().unwrap_or(1.0) as f32;
            t1_inc_prev = t1_inc_cur;
            t2_inc_prev = t2_inc_cur;
        }
        let sine = |n: usize| -> Vec<f32> {
            (0..n)
                .map(|i| (((i as f64 + 0.5) * (std::f64::consts::PI / (2.0 * n as f64))) as f32).sin())
                .collect()
        };
        Self {
            pow2sf_tab,
            pow34sf_tab,
            kbd_long: crate::ac3::kbd::window_float(4.0, 1024),
            kbd_short: crate::ac3::kbd::window_float(6.0, 128),
            sine_long: sine(1024),
            sine_short: sine(128),
        }
    }

    pub(crate) fn window(&self, short: bool, kbd: bool) -> &[f32] {
        match (short, kbd) {
            (false, false) => &self.sine_long,
            (false, true) => &self.kbd_long,
            (true, false) => &self.sine_short,
            (true, true) => &self.kbd_short,
        }
    }

    /// `ff_aac_pow2sf_tab[i]` (0 outside the table).
    pub(crate) fn pow2sf(&self, i: i32) -> f32 {
        usize::try_from(i)
            .ok()
            .and_then(|i| self.pow2sf_tab.get(i))
            .copied()
            .unwrap_or(0.0)
    }

    /// `ff_aac_pow34sf_tab[i]` (0 outside the table).
    pub(crate) fn pow34sf(&self, i: i32) -> f32 {
        usize::try_from(i)
            .ok()
            .and_then(|i| self.pow34sf_tab.get(i))
            .copied()
            .unwrap_or(0.0)
    }
}

/// `IndividualChannelStream`.
#[derive(Clone)]
pub(crate) struct Ics {
    pub max_sfb: usize,
    pub window_sequence: Arr<i32, 2>,
    pub use_kb_window: Arr<i32, 2>,
    pub group_len: Arr<u8, 8>,
    pub swb_offset: &'static [u16],
    pub swb_sizes: &'static [u8],
    pub num_swb: usize,
    pub num_windows: usize,
    pub tns_max_bands: usize,
    pub window_clipping: Arr<u8, 8>,
    pub clip_avoidance_factor: f32,
}

impl Ics {
    /// `group_len[w]`, at least 1 so every `w += group_len[w]` loop advances.
    pub(crate) fn group_len(&self, w: usize) -> usize {
        usize::from(self.group_len[w]).max(1)
    }

    /// `swb_sizes[g]` (0 outside the table).
    pub(crate) fn swb_size(&self, g: usize) -> usize {
        self.swb_sizes.get(g).copied().map_or(0, usize::from)
    }

    /// `swb_offset[g]` (the last offset outside the table).
    pub(crate) fn swb_off(&self, g: usize) -> usize {
        self.swb_offset
            .get(g)
            .or(self.swb_offset.last())
            .copied()
            .map_or(0, usize::from)
    }
}

/// `TemporalNoiseShaping`.
#[derive(Clone, Default)]
pub(crate) struct Tns {
    pub present: bool,
    pub n_filt: Arr<usize, 8>,
    pub length: Arr<Arr<usize, 4>, 8>,
    pub direction: Arr<Arr<u32, 4>, 8>,
    pub order: Arr<Arr<usize, 4>, 8>,
    pub coef_idx: Arr<Arr<Arr<i32, TNS_MAX_ORDER>, 4>, 8>,
    pub coef: Arr<Arr<Arr<f32, TNS_MAX_ORDER>, 4>, 8>,
}

/// `SingleChannelElement`.
#[derive(Clone)]
pub(crate) struct Sce {
    pub ics: Ics,
    pub tns: Tns,
    pub band_type: Arr<i32, 128>,
    pub band_alt: Arr<i32, 128>,
    pub sf_idx: Arr<i32, 128>,
    pub zeroes: Arr<u8, 128>,
    pub can_pns: Arr<u8, 128>,
    pub is_ener: Arr<f32, 128>,
    pub pns_ener: Arr<f32, 128>,
    pub pcoeffs: Arr<f32, 1024>,
    pub coeffs: Arr<f32, 1024>,
    pub ret_buf: Arr<f32, 2048>,
}

impl Sce {
    fn new() -> Self {
        Self {
            ics: Ics {
                max_sfb: 0,
                window_sequence: Arr::new(0),
                use_kb_window: Arr::new(0),
                group_len: Arr::new(0),
                swb_offset: &[],
                swb_sizes: &[],
                num_swb: 0,
                num_windows: 0,
                tns_max_bands: 0,
                window_clipping: Arr::new(0),
                clip_avoidance_factor: 0.0,
            },
            tns: Tns::default(),
            band_type: Arr::new(0),
            band_alt: Arr::new(0),
            sf_idx: Arr::new(0),
            zeroes: Arr::new(0),
            can_pns: Arr::new(0),
            is_ener: Arr::new(0.0),
            pns_ener: Arr::new(0.0),
            pcoeffs: Arr::new(0.0),
            coeffs: Arr::new(0.0),
            ret_buf: Arr::new(0.0),
        }
    }
}

/// `ChannelElement`.
#[derive(Clone)]
pub(crate) struct Cpe {
    pub common_window: bool,
    pub ms_mode: u32,
    pub is_mode: bool,
    pub ms_mask: Arr<u8, 128>,
    pub is_mask: Arr<u8, 128>,
    pub ch: [Sce; 2],
}

/// What the coder functions share (`AACEncContext` without the channel elements).
pub(crate) struct Ctx {
    pub tables: Tables,
    pub q: QuantState,
    pub psy: Psy,
    pub pb: BitWriter,
    pub lambda: f32,
    pub random_state: i32,
    pub scoefs: Vec<f32>,
    pub lpc_buf: Vec<f64>,
    pub sample_rate: u32,
    pub sr_index: usize,
    pub bit_rate: i64,
    pub channels: usize,
    pub cur_channel: usize,
}

/// The PCE fields of `AACPCEInfo`.
struct PceInfo {
    num_ele: [usize; 4],
    pairing: [[u32; 8]; 3],
    index: [[u32; 8]; 4],
}

/// One encoded frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AacPacket {
    /// The raw AAC frame (no ADTS header).
    pub data: Vec<u8>,
    /// Presentation time in samples, counted from the first input sample (the first packet starts at -1024).
    pub pts: i64,
    /// Samples the packet covers.
    pub duration: i64,
}

/// The encoder (`AACEncContext` and the `AVCodecContext` fields it uses).
pub struct AacEncoder {
    ctx: Ctx,
    cpes: Vec<Cpe>,
    planar: Vec<Vec<f32>>,
    chan_map: Vec<i32>,
    reorder: Vec<usize>,
    extradata: Vec<u8>,
    mdct1024: Mdct<f32>,
    mdct128: Mdct<f32>,
    last_frame_pb_count: i32,
    frame_num: u64,
    afq: Afq,
    /// Samples given to [`AacEncoder::encode`] so far: the times it gives the queue.
    fed: i64,
    /// Set by the first drain call: `frame_num` stops counting after it (encode.c bumps it once per call that
    /// sends a frame or starts draining).
    draining: bool,
    /// `mid_side`: -1 (search), 0 (off).
    mid_side: i32,
}

/// `AudioFrameQueue` (`audio_frame_queue.c`): the times and lengths of the frames given to the encoder, which the
/// packets take back out 1024 samples at a time. The C keeps the first slot after the queue empties and goes on
/// moving its time; `slots` keeps it too, `count` is the C's `frame_count`.
#[derive(Debug, Clone)]
struct Afq {
    /// `(pts, duration)` per frame, in samples.
    slots: VecDeque<(i64, i64)>,
    count: usize,
    remaining_delay: i64,
    remaining_samples: i64,
}

impl Afq {
    fn new(delay: i64) -> Self {
        Self {
            slots: VecDeque::new(),
            count: 0,
            remaining_delay: delay,
            remaining_samples: delay,
        }
    }

    /// `ff_af_queue_add`.
    fn add(&mut self, nb_samples: i64, pts: i64) {
        self.slots.truncate(self.count);
        self.slots
            .push_back((pts - self.remaining_delay, nb_samples + self.remaining_delay));
        self.remaining_delay = 0;
        self.remaining_samples += nb_samples;
        self.count += 1;
    }

    /// `ff_af_queue_remove`: the time of the first sample left and the samples removed (at most `nb_samples`).
    fn remove(&mut self, nb_samples: i64) -> (i64, i64) {
        let out_pts = self.slots.front().map_or(0, |f| f.0);
        let mut left = nb_samples;
        let mut removed = 0;
        let mut i = 0;
        while left != 0 && i < self.count {
            let Some(frame) = self.slots.get_mut(i) else {
                break;
            };
            let n = frame.1.min(left);
            frame.1 -= n;
            frame.0 += n;
            left -= n;
            removed += n;
            i += 1;
        }
        self.remaining_samples -= removed;
        if i > 0 && self.slots.get(i - 1).is_some_and(|f| f.1 != 0) {
            i -= 1;
        }
        // memmove(frames, frames + i, frame_count - i): the slots past the count stay as they were.
        let kept: Vec<(i64, i64)> = self.slots.iter().skip(i).take(self.count - i).copied().collect();
        for (slot, value) in self.slots.iter_mut().zip(kept) {
            *slot = value;
        }
        self.count -= i;
        if left != 0
            && let Some(first) = self.slots.front_mut()
        {
            first.0 += left;
        }
        (out_pts, removed)
    }
}

/// The layouts FFmpeg codes without a PCE (`aac_normal_chan_layouts`), with `aac_chan_configs` and `aac_chan_maps`.
fn normal_layout(mask: u64) -> Option<(Vec<i32>, Vec<usize>)> {
    Some(match mask {
        0x4 => (vec![TYPE_SCE], vec![0]),
        0x3 => (vec![TYPE_CPE], vec![0, 1]),
        0x7 => (vec![TYPE_SCE, TYPE_CPE], vec![2, 0, 1]),
        0x107 => (vec![TYPE_SCE, TYPE_CPE, TYPE_SCE], vec![2, 0, 1, 3]),
        0x37 => (vec![TYPE_SCE, TYPE_CPE, TYPE_CPE], vec![2, 0, 1, 3, 4]),
        0x3F => (vec![TYPE_SCE, TYPE_CPE, TYPE_CPE, TYPE_LFE], vec![2, 0, 1, 4, 5, 3]),
        0x63F => (
            vec![TYPE_SCE, TYPE_CPE, TYPE_CPE, TYPE_CPE, TYPE_LFE],
            vec![2, 0, 1, 6, 7, 4, 5, 3],
        ),
        _ => return None,
    })
}

/// The PCE layouts supported here (entries of `aac_pce_configs`): 5.1 and 5.0 with side channels, as the AC-3
/// decoder gives them.
fn pce_layout(mask: u64) -> Option<(Vec<i32>, Vec<usize>, PceInfo)> {
    match mask {
        // AV_CHANNEL_LAYOUT_5POINT1
        0x60F => Some((
            vec![TYPE_CPE, TYPE_SCE, TYPE_SCE, TYPE_CPE],
            vec![0, 1, 2, 3, 4, 5],
            PceInfo {
                num_ele: [2, 1, 1, 0],
                pairing: [[1, 0, 0, 0, 0, 0, 0, 0], [0; 8], [1, 0, 0, 0, 0, 0, 0, 0]],
                index: [[0; 8], [1, 0, 0, 0, 0, 0, 0, 0], [1, 0, 0, 0, 0, 0, 0, 0], [0; 8]],
            },
        )),
        _ => None,
    }
}

impl AacEncoder {
    /// `aac_encode_init` with FFmpeg's defaults. `layout_mask` is the FFmpeg channel mask of the input (native order),
    /// `bit_rate` in bits per second (0 picks FFmpeg's default for the layout).
    ///
    /// # Errors
    /// An unsupported sample rate or layout.
    pub fn new(sample_rate: u32, layout_mask: u64, bit_rate: i64) -> Result<Self, AacEncError> {
        let sr_index = SAMPLE_RATES
            .iter()
            .position(|&r| r == sample_rate)
            .ok_or(AacEncError::SampleRate(sample_rate))?;
        let (chan_map, reorder, pce) = match normal_layout(layout_mask) {
            Some((m, r)) => (m, r, None),
            None => {
                let (m, r, p) = pce_layout(layout_mask).ok_or(AacEncError::Layout(layout_mask))?;
                (m, r, Some(p))
            }
        };
        let channels = reorder.len();
        let mut bit_rate = bit_rate;
        if bit_rate <= 0 {
            bit_rate = chan_map
                .iter()
                .map(|&t| match t {
                    TYPE_CPE => 128_000,
                    TYPE_LFE => 16_000,
                    _ => 69_000,
                })
                .sum();
        }
        let max_rate = 6144.0 * channels as f64 / 1024.0 * f64::from(sample_rate);
        let bit_rate = if (bit_rate as f64) < max_rate {
            bit_rate
        } else {
            max_rate as i64
        };
        let mid_side = if channels > 3 { 0 } else { -1 };

        let extradata = audio_specific_config(sr_index, channels, pce.as_ref());
        let table = |t: &[&'static [u8]]| t.get(sr_index).copied().ok_or(AacEncError::SampleRate(sample_rate));
        let count = |t: &[u8]| {
            t.get(sr_index)
                .copied()
                .map(usize::from)
                .ok_or(AacEncError::SampleRate(sample_rate))
        };
        let sizes = [table(&SWB_SIZE_1024)?, table(&SWB_SIZE_128)?];
        let lengths = [count(&NUM_SWB_1024)?, count(&NUM_SWB_128)?];
        let groups: Vec<bool> = chan_map.iter().map(|&t| t == TYPE_CPE).collect();
        let psy = Psy::new(bit_rate, channels, sample_rate, sizes, lengths, &groups).ok_or(AacEncError::Internal)?;
        let mdct1024 = Mdct::<f32>::new(1024, false, 32768.0).map_err(|_| AacEncError::Internal)?;
        let mdct128 = Mdct::<f32>::new(128, false, 32768.0).map_err(|_| AacEncError::Internal)?;
        let cpe = Cpe {
            common_window: false,
            ms_mode: 0,
            is_mode: false,
            ms_mask: Arr::new(0),
            is_mask: Arr::new(0),
            ch: [Sce::new(), Sce::new()],
        };
        Ok(Self {
            ctx: Ctx {
                tables: Tables::new(),
                q: QuantState::default(),
                psy,
                pb: BitWriter::new(),
                lambda: 120.0,
                random_state: 0x1f2e_3d4c,
                scoefs: vec![0.0; 1024],
                lpc_buf: vec![0.0; 2 * FRAME_SIZE + 2 + 20],
                sample_rate,
                sr_index,
                bit_rate,
                channels,
                cur_channel: 0,
            },
            cpes: vec![cpe; chan_map.len()],
            planar: vec![vec![0.0; 3 * 1024]; channels],
            chan_map,
            reorder,
            extradata,
            mdct1024,
            mdct128,
            last_frame_pb_count: 0,
            frame_num: 0,
            afq: Afq::new(INITIAL_PADDING as i64),
            fed: 0,
            draining: false,
            mid_side,
        })
    }

    /// The AudioSpecificConfig (`extradata`).
    pub fn extradata(&self) -> &[u8] {
        &self.extradata
    }

    /// The bit rate after FFmpeg's clamp (what it reports as the stream's bit rate).
    pub fn bit_rate(&self) -> i64 {
        self.ctx.bit_rate
    }

    /// Number of input channels.
    pub fn channels(&self) -> usize {
        self.ctx.channels
    }

    /// Sample rate.
    pub fn sample_rate(&self) -> u32 {
        self.ctx.sample_rate
    }

    /// [`encode_at`](Self::encode_at) with times that start at 0 and continue without gaps.
    ///
    /// # Errors
    /// As [`encode_at`](Self::encode_at).
    pub fn encode(&mut self, frame: Option<&[&[f32]]>) -> Result<Option<AacPacket>, AacEncError> {
        let pts = self.fed;
        if let Some(planes) = frame {
            self.fed += planes.first().map_or(0, |p| p.len() as i64);
        }
        self.encode_at(frame.map(|planes| (planes, pts)))
    }

    /// `aac_encode_frame`: `Some((planes, pts))` gives one frame (one plane per channel in FFmpeg's order, each the
    /// same length of at most 1024 samples; only the last frame may be shorter) and the time of its first sample in
    /// samples; `None` drains. Returns the next packet once there is one (its time is the frame's less the encoder's
    /// delay of 1024, `audio_frame_queue.c`); draining returns `None` when nothing is left.
    ///
    /// # Errors
    /// A malformed frame or non-finite input.
    pub fn encode_at(&mut self, frame: Option<(&[&[f32]], i64)>) -> Result<Option<AacPacket>, AacEncError> {
        let nb_samples = match frame {
            Some((planes, pts)) => {
                let n = planes.first().map_or(0, |p| p.len());
                if planes.len() != self.ctx.channels || n > FRAME_SIZE || planes.iter().any(|p| p.len() != n) {
                    return Err(AacEncError::Frame);
                }
                self.afq.add(n as i64, pts);
                n
            }
            None => {
                if self.afq.remaining_samples == 0 || self.afq.slots.is_empty() {
                    return Ok(None);
                }
                0
            }
        };
        let frame = frame.map(|(planes, _)| planes);
        // copy_input_samples
        let end = 2048 + nb_samples;
        for ch in 0..self.ctx.channels {
            let buf = self.planar.get_mut(ch).ok_or(AacEncError::Internal)?;
            buf.copy_within(2048..3072, 1024);
            if let Some(planes) = frame {
                let src = self
                    .reorder
                    .get(ch)
                    .and_then(|&r| planes.get(r))
                    .ok_or(AacEncError::Frame)?;
                let dst = buf.get_mut(2048..end).unwrap_or(&mut []);
                for (d, &v) in dst.iter_mut().zip(src.iter()) {
                    *d = v;
                }
            }
            buf.get_mut(end..3072).unwrap_or(&mut []).fill(0.0);
        }
        let frame_num = self.frame_num;
        if frame.is_some() || !self.draining {
            self.frame_num += 1;
        }
        if frame.is_none() {
            self.draining = true;
        }
        if frame_num == 0 {
            return Ok(None);
        }
        let data = self.encode_frame(frame.is_some(), frame_num)?;
        let (pts, removed) = self.afq.remove(FRAME_SIZE as i64);
        Ok(Some(AacPacket {
            data,
            pts,
            duration: removed,
        }))
    }

    fn encode_frame(&mut self, have_frame: bool, frame_num: u64) -> Result<Vec<u8>, AacEncError> {
        let mut windows: Arr<WindowInfo, 16> = Arr::default();
        let sr_index = self.ctx.sr_index;
        let mut start_ch = 0;
        for (i, &tag) in self.chan_map.iter().enumerate() {
            let chans = if tag == TYPE_CPE { 2 } else { 1 };
            let cpe = self.cpes.get_mut(i).ok_or(AacEncError::Internal)?;
            for (ch, sce) in cpe.ch.iter_mut().take(chans).enumerate() {
                let cur = start_ch + ch;
                let audio = self.planar.get_mut(cur).ok_or(AacEncError::Internal)?;
                let wi = if tag == TYPE_LFE {
                    sce.ics.num_swb = if sr_index >= 8 { 1 } else { 3 };
                    WindowInfo {
                        window_type: Arr::from([ONLY_LONG_SEQUENCE, ONLY_LONG_SEQUENCE, 0]),
                        window_shape: 0,
                        num_windows: 1,
                        grouping: Arr::from([1, 0, 0, 0, 0, 0, 0, 0]),
                        clipping: Arr::new(0.0),
                    }
                } else {
                    let la = if have_frame { Some(1024 + 448 + 64) } else { None };
                    self.ctx.psy.window(audio, la, cur, sce.ics.window_sequence[0])
                };
                let short = wi.num_windows == 8;
                let ics = &mut sce.ics;
                ics.window_sequence[1] = ics.window_sequence[0];
                ics.window_sequence[0] = wi.window_type[0];
                ics.use_kb_window[1] = ics.use_kb_window[0];
                ics.use_kb_window[0] = wi.window_shape;
                ics.num_windows = wi.num_windows;
                ics.swb_sizes = self.ctx.psy.bands(short);
                if tag != TYPE_LFE {
                    ics.num_swb = self.ctx.psy.num_bands(short);
                }
                ics.max_sfb = ics.max_sfb.min(ics.num_swb);
                let eight = wi.window_type[0] == EIGHT_SHORT_SEQUENCE;
                let (offsets, tns_bands) = if eight {
                    (SWB_OFFSET_128.as_slice(), TNS_MAX_BANDS_128.as_slice())
                } else {
                    (SWB_OFFSET_1024.as_slice(), TNS_MAX_BANDS_1024.as_slice())
                };
                ics.swb_offset = offsets.get(sr_index).copied().ok_or(AacEncError::Internal)?;
                ics.tns_max_bands = tns_bands
                    .get(sr_index)
                    .copied()
                    .map(usize::from)
                    .ok_or(AacEncError::Internal)?;
                for w in 0..ics.num_windows.min(8) {
                    ics.group_len[w] = u8::try_from(wi.grouping[w]).unwrap_or(0);
                }
                let mut wi = wi;
                let mut clip_avoidance_factor = 0.0_f32;
                let wlen = 2048 / ics.num_windows.max(1);
                for w in 0..ics.num_windows.min(8) {
                    let mut max = 0.0_f32;
                    for &v in audio.iter().skip(w * 128).take(wlen) {
                        max = ffmax(max, v.abs());
                    }
                    wi.clipping[w] = max;
                }
                for w in 0..ics.num_windows.min(8) {
                    if wi.clipping[w] > CLIP_AVOIDANCE_FACTOR {
                        ics.window_clipping[w] = 1;
                        clip_avoidance_factor = ffmax(clip_avoidance_factor, wi.clipping[w]);
                    } else {
                        ics.window_clipping[w] = 0;
                    }
                }
                ics.clip_avoidance_factor = if clip_avoidance_factor > CLIP_AVOIDANCE_FACTOR {
                    CLIP_AVOIDANCE_FACTOR / clip_avoidance_factor
                } else {
                    1.0
                };
                apply_window_and_mdct(&self.ctx.tables, &mut self.mdct1024, &mut self.mdct128, sce, audio)?;
                if sce
                    .coeffs
                    .iter()
                    .any(|c| f64::from(c.abs()).partial_cmp(&1e16) != Some(std::cmp::Ordering::Less))
                {
                    return Err(AacEncError::NonFinite);
                }
                avoid_clipping(sce);
                windows[cur] = wi;
            }
            start_ch += chans;
        }

        let mut its = 0;
        let (mut ms_mode, mut is_mode, mut tns_mode) = (false, false, false);
        let channels = self.ctx.channels;
        let rate_bits_full = self.ctx.bit_rate * 1024 / i64::from(self.ctx.sample_rate);
        let max_bits = 6144 * channels as i32 - 3;
        loop {
            self.ctx.pb = BitWriter::new();
            if frame_num & 0xFF == 1 {
                put_bitstream_info(&mut self.ctx.pb, LIBAVCODEC_IDENT);
            }
            let mut start_ch = 0;
            let mut target_bits = 0_i32;
            let mut chan_el_counter: Arr<u32, 4> = Arr::new(0);
            for (i, &tag) in self.chan_map.iter().enumerate() {
                let chans = if tag == TYPE_CPE { 2 } else { 1 };
                let wi = windows
                    .as_slice()
                    .get(start_ch..start_ch + chans)
                    .ok_or(AacEncError::Internal)?;
                let cpe = self.cpes.get_mut(i).ok_or(AacEncError::Internal)?;
                cpe.common_window = false;
                cpe.is_mask.fill(0);
                cpe.ms_mask.fill(0);
                let tag_idx = usize::try_from(tag).map_err(|_| AacEncError::Internal)?;
                self.ctx.pb.put(3, tag as u32);
                self.ctx.pb.put(4, chan_el_counter[tag_idx]);
                chan_el_counter[tag_idx] += 1;
                for sce in cpe.ch.iter_mut().take(chans) {
                    sce.tns = Tns::default();
                    for bt in sce.band_type.iter_mut() {
                        if *bt > RESERVED_BT {
                            *bt = 0;
                        }
                    }
                }
                self.ctx.psy.bitres_alloc = -1;
                self.ctx.psy.bitres_bits = self.last_frame_pb_count / channels as i32;
                {
                    let coeffs: Vec<&[f32]> = cpe.ch.iter().take(chans).map(|s| s.coeffs.as_slice()).collect();
                    self.ctx.psy.analyze(start_ch, &coeffs, wi);
                }
                if self.ctx.psy.bitres_alloc > 0 {
                    target_bits =
                        c_f2i(target_bits as f32 + self.ctx.psy.bitres_alloc as f32 * (self.ctx.lambda / 120.0));
                    self.ctx.psy.bitres_alloc /= chans as i32;
                }
                for (ch, sce) in cpe.ch.iter_mut().take(chans).enumerate() {
                    self.ctx.cur_channel = start_ch + ch;
                    coder::mark_pns(&mut self.ctx, sce);
                    let lambda = self.ctx.lambda;
                    coder::search_for_quantizers_twoloop(&mut self.ctx, sce, lambda);
                }
                if chans > 1
                    && let (Some(a), Some(b)) = (wi.first(), wi.get(1))
                    && a.window_type[0] == b.window_type[0]
                    && a.window_shape == b.window_shape
                {
                    cpe.common_window = (0..a.num_windows.min(8)).all(|w| a.grouping[w] == b.grouping[w]);
                }
                for (ch, sce) in cpe.ch.iter_mut().take(chans).enumerate() {
                    self.ctx.cur_channel = start_ch + ch;
                    tns::search_for_tns(&mut self.ctx, sce);
                    tns::apply_tns(sce);
                    if sce.tns.present {
                        tns_mode = true;
                    }
                    coder::search_for_pns(&mut self.ctx, sce);
                }
                self.ctx.cur_channel = start_ch;
                is::search_for_is(&mut self.ctx, cpe);
                if cpe.is_mode {
                    is_mode = true;
                }
                apply_intensity_stereo(cpe);
                if self.mid_side != 0 {
                    coder::search_for_ms(&mut self.ctx, cpe);
                    apply_mid_side_stereo(cpe);
                }
                adjust_frame_information(cpe, chans);
                if chans == 2 {
                    self.ctx.pb.put(1, u32::from(cpe.common_window));
                    if cpe.common_window {
                        put_ics_info(&mut self.ctx.pb, &cpe.ch[0].ics);
                        encode_ms_info(&mut self.ctx.pb, cpe);
                        if cpe.ms_mode != 0 {
                            ms_mode = true;
                        }
                    }
                }
                let common = cpe.common_window;
                for (ch, sce) in cpe.ch.iter_mut().take(chans).enumerate() {
                    self.ctx.cur_channel = start_ch + ch;
                    encode_individual_channel(&mut self.ctx, sce, common)?;
                }
                start_ch += chans;
            }

            // rate control
            let frame_bits = self.ctx.pb.count() as i32;
            let rate_bits = (rate_bits_full as i32).min(max_bits);
            let mut too_many_bits = target_bits.max(rate_bits);
            too_many_bits = too_many_bits.min(max_bits);
            let mut too_few_bits = (rate_bits - rate_bits / 4).max(target_bits).min(too_many_bits);
            too_few_bits -= too_few_bits / 8;
            too_many_bits += too_many_bits / 2;
            if its == 0
                || (its < 5 && (frame_bits < too_few_bits || frame_bits > too_many_bits))
                || frame_bits >= max_bits
            {
                let mut ratio = rate_bits as f32 / frame_bits as f32;
                if frame_bits >= too_few_bits && frame_bits <= too_many_bits {
                    ratio = ratio.sqrt().sqrt();
                    ratio = ffmin(ffmax(ratio, 0.9), 1.1);
                } else {
                    ratio = ratio.sqrt();
                }
                self.ctx.lambda = ffmin(ffmax(self.ctx.lambda * ratio, f32::EPSILON), 65536.0);
                if ratio > 0.9 && ratio < 1.1 {
                    break;
                }
                if is_mode || ms_mode || tns_mode {
                    // FFmpeg takes the element size from the last element's tag here (`tag` is stale), so with a
                    // last element that is not a pair only the first channel of each element is restored. Kept for
                    // identical output.
                    let last_tag = self.chan_map.last().copied().unwrap_or(TYPE_SCE);
                    let chans = if last_tag == TYPE_CPE { 2 } else { 1 };
                    for cpe in &mut self.cpes {
                        for sce in cpe.ch.iter_mut().take(chans) {
                            sce.coeffs = sce.pcoeffs;
                        }
                    }
                }
                its += 1;
            } else {
                break;
            }
        }
        self.ctx.pb.put(3, TYPE_END);
        let pb = std::mem::take(&mut self.ctx.pb);
        let data = pb.finish();
        self.last_frame_pb_count = i32::try_from(data.len() * 8).map_err(|_| AacEncError::Internal)?;
        Ok(data)
    }
}

/// `put_audio_specific_config` (with `put_pce`).
fn audio_specific_config(sr_index: usize, channels: usize, pce: Option<&PceInfo>) -> Vec<u8> {
    let mut pb = BitWriter::new();
    let chan_cfg = if pce.is_some() {
        0
    } else {
        channels - usize::from(channels == 8)
    };
    pb.put(5, 2); // AAC LC (profile 1) + 1
    pb.put(4, sr_index as u32);
    pb.put(4, chan_cfg as u32);
    pb.put(1, 0);
    pb.put(1, 0);
    pb.put(1, 0);
    if let Some(pce) = pce {
        pb.put(4, 0);
        pb.put(2, 1); // AV_PROFILE_AAC_LOW
        pb.put(4, sr_index as u32);
        pb.put(4, pce.num_ele[0] as u32);
        pb.put(4, pce.num_ele[1] as u32);
        pb.put(4, pce.num_ele[2] as u32);
        pb.put(2, pce.num_ele[3] as u32);
        pb.put(3, 0);
        pb.put(4, 0);
        pb.put(1, 0);
        pb.put(1, 0);
        pb.put(1, 0);
        for (i, (&n, row)) in pce.num_ele.iter().zip(&pce.index).enumerate() {
            for (j, &index) in row.iter().take(n).enumerate() {
                // Only the first three element kinds carry `is_cpe`.
                if let Some(&pair) = pce.pairing.get(i).and_then(|r| r.get(j)) {
                    pb.put(1, pair);
                }
                pb.put(4, index);
            }
        }
        pb.align();
        pb.put(8, LIBAVCODEC_IDENT.len() as u32);
        for b in LIBAVCODEC_IDENT.bytes() {
            pb.put(8, u32::from(b));
        }
    }
    pb.put(11, 0x2b7);
    pb.put(5, 5); // AOT_SBR
    pb.put(1, 0);
    pb.finish()
}

/// `apply_window_and_mdct` with the four window shapes.
fn apply_window_and_mdct(
    tables: &Tables,
    mdct1024: &mut Mdct<f32>,
    mdct128: &mut Mdct<f32>,
    sce: &mut Sce,
    audio: &mut [f32],
) -> Result<(), AacEncError> {
    let long = |kb: i32| {
        if kb != 0 {
            &tables.kbd_long[..]
        } else {
            &tables.sine_long[..]
        }
    };
    let short = |kb: i32| {
        if kb != 0 {
            &tables.kbd_short[..]
        } else {
            &tables.sine_short[..]
        }
    };
    let a = |i: usize| audio.get(i).copied().unwrap_or(0.0);
    let kb = sce.ics.use_kb_window;
    let out = &mut sce.ret_buf;
    let fmul = |out: &mut [f32], off: usize, win: &[f32]| {
        for (i, (o, &w)) in out.iter_mut().zip(win).enumerate() {
            *o = a(off + i) * w;
        }
    };
    let fmul_rev = |out: &mut [f32], off: usize, win: &[f32]| {
        let n = out.len();
        for (i, o) in out.iter_mut().enumerate() {
            *o = a(off + i) * win.get(n - 1 - i).copied().unwrap_or(0.0);
        }
    };
    match sce.ics.window_sequence[0] {
        LONG_START_SEQUENCE => {
            fmul(&mut out[..1024], 0, long(kb[1]));
            for i in 0..448 {
                out[1024 + i] = a(1024 + i);
            }
            fmul_rev(&mut out[1024 + 448..1024 + 576], 1024 + 448, short(kb[0]));
            out[1024 + 576..].fill(0.0);
        }
        LONG_STOP_SEQUENCE => {
            out[..448].fill(0.0);
            fmul(&mut out[448..576], 448, short(kb[1]));
            for i in 576..1024 {
                out[i] = a(i);
            }
            fmul_rev(&mut out[1024..], 1024, long(kb[0]));
        }
        EIGHT_SHORT_SEQUENCE => {
            for w in 0..8 {
                let off = 448 + w * 128;
                let o = w * 256;
                fmul(
                    &mut out[o..o + 128],
                    off,
                    if w != 0 { short(kb[1]) } else { short(kb[0]) },
                );
                fmul_rev(&mut out[o + 128..o + 256], off + 128, short(kb[0]));
            }
        }
        _ => {
            fmul(&mut out[..1024], 0, long(kb[0]));
            fmul_rev(&mut out[1024..], 1024, long(kb[1]));
        }
    }
    if sce.ics.window_sequence[0] == EIGHT_SHORT_SEQUENCE {
        for i in 0..8 {
            mdct128
                .transform(
                    &mut sce.coeffs[i * 128..(i + 1) * 128],
                    &sce.ret_buf[i * 256..(i + 1) * 256],
                )
                .map_err(|_| AacEncError::Internal)?;
        }
    } else {
        mdct1024
            .transform(sce.coeffs.as_mut_slice(), sce.ret_buf.as_slice())
            .map_err(|_| AacEncError::Internal)?;
    }
    audio.copy_within(1024..2048, 0);
    sce.pcoeffs = sce.coeffs;
    Ok(())
}

/// `avoid_clipping`.
fn avoid_clipping(sce: &mut Sce) {
    let f = sce.ics.clip_avoidance_factor;
    if f < 1.0 {
        for w in 0..sce.ics.num_windows {
            let mut start = 0;
            for i in 0..sce.ics.max_sfb {
                let size = sce.ics.swb_size(i);
                for c in sce.coeffs.iter_mut().skip(start + w * 128).take(size) {
                    *c *= f;
                }
                start += size;
            }
        }
    }
}

/// `put_ics_info`.
fn put_ics_info(pb: &mut BitWriter, info: &Ics) {
    pb.put(1, 0);
    pb.put(2, info.window_sequence[0] as u32);
    pb.put(1, info.use_kb_window[0] as u32);
    if info.window_sequence[0] != EIGHT_SHORT_SEQUENCE {
        pb.put(6, info.max_sfb as u32);
        pb.put(1, 0);
    } else {
        pb.put(4, info.max_sfb as u32);
        for w in 1..8 {
            pb.put(1, u32::from(info.group_len[w] == 0));
        }
    }
}

/// `encode_ms_info`.
fn encode_ms_info(pb: &mut BitWriter, cpe: &Cpe) {
    pb.put(2, cpe.ms_mode);
    if cpe.ms_mode == 1 {
        let ics = &cpe.ch[0].ics;
        let mut w = 0;
        while w < ics.num_windows {
            for i in 0..ics.max_sfb {
                pb.put(1, u32::from(cpe.ms_mask[(w * 16 + i) & 127]));
            }
            w += ics.group_len(w);
        }
    }
}

/// `adjust_frame_information`.
fn adjust_frame_information(cpe: &mut Cpe, chans: usize) {
    for sce in cpe.ch.iter_mut().take(chans) {
        let ics = &mut sce.ics;
        let mut maxsfb = 0;
        let mut w = 0;
        while w < ics.num_windows {
            let mut cmaxsfb = ics.num_swb;
            while cmaxsfb > 0 && sce.zeroes[(w * 16 + cmaxsfb - 1) & 127] != 0 {
                cmaxsfb -= 1;
            }
            maxsfb = maxsfb.max(cmaxsfb);
            w += ics.group_len(w);
        }
        ics.max_sfb = maxsfb;
        let mut w = 0;
        while w < ics.num_windows {
            let gl = ics.group_len(w);
            for g in 0..ics.max_sfb {
                let mut i = 1;
                for w2 in w..w + gl {
                    if sce.zeroes[(w2 * 16 + g) & 127] == 0 {
                        i = 0;
                        break;
                    }
                }
                sce.zeroes[(w * 16 + g) & 127] = i;
            }
            w += gl;
        }
    }
    if chans > 1 && cpe.common_window {
        let max_sfb = cpe.ch[0].ics.max_sfb.max(cpe.ch[1].ics.max_sfb);
        cpe.ch[0].ics.max_sfb = max_sfb;
        cpe.ch[1].ics.max_sfb = max_sfb;
        let num_windows = cpe.ch[0].ics.num_windows;
        let mut msc = 0;
        for w in 0..num_windows {
            for i in 0..max_sfb {
                if cpe.ms_mask[(w * 16 + i) & 127] != 0 {
                    msc += 1;
                }
            }
        }
        cpe.ms_mode = if msc == 0 || max_sfb == 0 {
            0
        } else if msc < max_sfb * num_windows {
            1
        } else {
            2
        };
    }
}

/// `apply_intensity_stereo`.
fn apply_intensity_stereo(cpe: &mut Cpe) {
    if !cpe.common_window {
        return;
    }
    let ics = cpe.ch[0].ics.clone();
    let [ch0, ch1] = &mut cpe.ch;
    let mut w = 0;
    while w < ics.num_windows {
        for w2 in 0..ics.group_len(w) {
            let mut start = (w + w2) * 128;
            for g in 0..ics.num_swb {
                let b = (w * 16 + g) & 127;
                let size = ics.swb_size(g);
                if cpe.is_mask[b] == 0 {
                    start += size;
                    continue;
                }
                let mut p = -1 + 2 * (ch1.band_type[b] - 14);
                let scale = ch0.is_ener[b];
                if cpe.ms_mask[b] != 0 {
                    p = -p;
                }
                for i in start..(start + size).min(1024) {
                    let sum = (ch0.coeffs[i] + p as f32 * ch1.coeffs[i]) * scale;
                    ch0.coeffs[i] = sum;
                    ch1.coeffs[i] = 0.0;
                }
                start += size;
            }
        }
        w += ics.group_len(w);
    }
}

/// `apply_mid_side_stereo`.
fn apply_mid_side_stereo(cpe: &mut Cpe) {
    if !cpe.common_window {
        return;
    }
    let ics = cpe.ch[0].ics.clone();
    let [ch0, ch1] = &mut cpe.ch;
    let mut w = 0;
    while w < ics.num_windows {
        for w2 in 0..ics.group_len(w) {
            let mut start = (w + w2) * 128;
            for g in 0..ics.num_swb {
                let b = (w * 16 + g) & 127;
                let size = ics.swb_size(g);
                if cpe.ms_mask[b] == 0
                    || cpe.is_mask[b] != 0
                    || ch0.band_type[b] >= NOISE_BT
                    || ch1.band_type[b] >= NOISE_BT
                {
                    start += size;
                    continue;
                }
                for i in start..(start + size).min(1024) {
                    let l = ((f64::from(ch0.coeffs[i] + ch1.coeffs[i])) * 0.5) as f32;
                    let r = l - ch1.coeffs[i];
                    ch0.coeffs[i] = l;
                    ch1.coeffs[i] = r;
                }
                start += size;
            }
        }
        w += ics.group_len(w);
    }
}

/// `encode_scale_factors`.
fn encode_scale_factors(pb: &mut BitWriter, sce: &Sce) -> Result<(), AacEncError> {
    let mut off_sf = sce.sf_idx[0];
    let mut off_pns = sce.sf_idx[0] - NOISE_OFFSET;
    let mut off_is = 0;
    let mut noise_flag = 1;
    let mut w = 0;
    while w < sce.ics.num_windows {
        for i in 0..sce.ics.max_sfb {
            let b = (w * 16 + i) & 127;
            if sce.zeroes[b] != 0 {
                continue;
            }
            let mut diff;
            if sce.band_type[b] == NOISE_BT {
                diff = sce.sf_idx[b] - off_pns;
                off_pns = sce.sf_idx[b];
                let first = noise_flag > 0;
                noise_flag -= 1;
                if first {
                    pb.put(NOISE_PRE_BITS, (diff + NOISE_PRE) as u32);
                    continue;
                }
            } else if sce.band_type[b] == INTENSITY_BT || sce.band_type[b] == INTENSITY_BT2 {
                diff = sce.sf_idx[b] - off_is;
                off_is = sce.sf_idx[b];
            } else {
                diff = sce.sf_idx[b] - off_sf;
                off_sf = sce.sf_idx[b];
            }
            diff += SCALE_DIFF_ZERO;
            let d = usize::try_from(diff).map_err(|_| AacEncError::Internal)?;
            let (Some(&bits), Some(&code)) = (SCALEFACTOR_BITS.get(d), SCALEFACTOR_CODE.get(d)) else {
                return Err(AacEncError::Internal);
            };
            pb.put(u32::from(bits), code);
        }
        w += sce.ics.group_len(w);
    }
    Ok(())
}

/// `encode_spectral_coeffs`.
fn encode_spectral_coeffs(ctx: &mut Ctx, sce: &Sce) {
    let mut w = 0;
    while w < sce.ics.num_windows {
        let mut start = 0;
        let gl = sce.ics.group_len(w);
        for i in 0..sce.ics.max_sfb {
            let size = sce.ics.swb_size(i);
            let b = (w * 16 + i) & 127;
            if sce.zeroes[b] != 0 {
                start += size;
                continue;
            }
            for w2 in w..w + gl {
                let off = start + w2 * 128;
                let input = sce.coeffs.as_slice().get(off..(off + size).min(1024)).unwrap_or(&[]);
                coder::quantize_and_encode_band(
                    ctx,
                    input,
                    size,
                    sce.sf_idx[b],
                    sce.band_type[b],
                    sce.ics.window_clipping[w] != 0,
                );
            }
            start += size;
        }
        w += gl;
    }
}

/// `encode_individual_channel`.
fn encode_individual_channel(ctx: &mut Ctx, sce: &mut Sce, common_window: bool) -> Result<(), AacEncError> {
    ctx.pb.put(8, sce.sf_idx[0] as u32);
    if !common_window {
        put_ics_info(&mut ctx.pb, &sce.ics);
    }
    // encode_band_info
    coder::set_special_band_scalefactors(sce);
    let mut w = 0;
    while w < sce.ics.num_windows {
        let gl = sce.ics.group_len(w);
        coder::codebook_trellis_rate(ctx, sce, w, gl);
        w += gl;
    }
    encode_scale_factors(&mut ctx.pb, sce)?;
    ctx.pb.put(1, 0); // no pulses
    ctx.pb.put(1, u32::from(sce.tns.present));
    tns::encode_tns_info(&mut ctx.pb, sce);
    ctx.pb.put(1, 0); // ssr
    encode_spectral_coeffs(ctx, sce);
    Ok(())
}

/// `put_bitstream_info`.
fn put_bitstream_info(pb: &mut BitWriter, name: &str) {
    let namelen = name.len() + 2;
    pb.put(3, TYPE_FIL);
    pb.put(4, namelen.min(15) as u32);
    if namelen >= 15 {
        pb.put(8, (namelen - 14) as u32);
    }
    pb.put(4, 0);
    let padbits = (8 - pb.count() % 8) % 8;
    pb.align();
    for b in name.bytes() {
        pb.put(8, u32::from(b));
    }
    pb.put(12 - padbits as u32, 0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_queue_follows_the_frame_times_less_the_delay() {
        let mut q = Afq::new(1024);
        q.add(1024, 0);
        assert_eq!(q.remove(1024), (-1024, 1024));
        q.add(1024, 1024);
        assert_eq!(q.remove(1024), (0, 1024));
        // A jump of 100 samples between frames shows in the next packet's time.
        q.add(1024, 2148);
        assert_eq!(q.remove(1024), (1024, 1024));
        q.add(500, 3172);
        assert_eq!(q.remove(1024), (2148, 1024));
        // Draining: what is left, then the stale first slot keeps counting on.
        assert_eq!(q.remove(1024), (3172, 500));
        assert_eq!(q.remaining_samples, 0);
    }

    #[test]
    fn encode_drains_to_the_input_length_plus_the_delay() {
        let mut enc = AacEncoder::new(48_000, 0x3, 128_000).expect("stereo at 48 kHz is supported");
        let plane = vec![0.25_f32; 700];
        let planes = [plane.as_slice(), plane.as_slice()];
        let mut packets = Vec::new();
        for _ in 0..3 {
            packets.extend(enc.encode(Some(&planes)).expect("a valid frame"));
        }
        while let Some(p) = enc.encode(None).expect("draining works") {
            packets.push(p);
        }
        let times: Vec<(i64, i64)> = packets.iter().map(|p| (p.pts, p.duration)).collect();
        assert_eq!(times, vec![(-1024, 1024), (0, 1024), (1024, 1024), (2048, 52)]);
    }

    #[test]
    fn c_conversions_follow_x86() {
        assert_eq!(c_f2i(f32::NAN), i32::MIN);
        assert_eq!(c_f2i(-1.9), -1);
        assert_eq!(c_f2i(3e9), i32::MIN);
        assert_eq!(c_d2i(2.9), 2);
    }

    #[test]
    fn pow2sf_table_matches_powers_of_two() {
        let t = Tables::new();
        assert_eq!(t.pow2sf(POW_SF2_ZERO), 1.0);
        assert_eq!(t.pow2sf(POW_SF2_ZERO + 4), 2.0);
        assert_eq!(t.pow2sf(-1), 0.0);
    }

    #[test]
    fn stereo_extradata_is_the_lc_config() {
        let e = AacEncoder::new(48_000, 0x3, 128_000).expect("stereo at 48 kHz is supported");
        // 2 (LC), 3 (48 kHz), 2 channels, then the SBR-absent sync extension
        assert_eq!(&e.extradata()[..2], &[0x11, 0x90]);
    }

    #[test]
    fn unsupported_layout_and_rate_are_refused() {
        assert!(matches!(
            AacEncoder::new(48_000, 0x33, 0),
            Err(AacEncError::Layout(0x33))
        ));
        assert!(matches!(
            AacEncoder::new(47_999, 0x3, 0),
            Err(AacEncError::SampleRate(47_999))
        ));
    }

    #[test]
    fn silence_encodes_and_drains() {
        let mut e = AacEncoder::new(48_000, 0x3, 128_000).expect("supported");
        let zeros = vec![0.0_f32; 1024];
        let planes: [&[f32]; 2] = [&zeros, &zeros];
        let mut packets = 0;
        for _ in 0..3 {
            if e.encode(Some(&planes)).expect("silence encodes").is_some() {
                packets += 1;
            }
        }
        while e.encode(None).expect("drain").is_some() {
            packets += 1;
        }
        // ceil((1024 + 3072) / 1024)
        assert_eq!(packets, 4);
    }
}
