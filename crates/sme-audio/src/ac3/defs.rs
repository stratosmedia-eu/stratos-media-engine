// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2000, 2001, 2002 Fabrice Bellard
// Copyright (c) Stratos Contributors. Modified: ported to Rust, enums with checked conversions, 2026-10-30.
// Derived from: ffmpeg/libavcodec/ac3defs.h @ 1041abdc962f
//! Constants and enumerations shared by the AC-3 and E-AC-3 code (`ac3defs.h`).

/// Maximum number of channels in E-AC-3 (`EAC3_MAX_CHANNELS`).
pub const EAC3_MAX_CHANNELS: usize = 16;
/// Maximum number of channels in AC-3, including the coupling channel (`AC3_MAX_CHANNELS`).
pub const AC3_MAX_CHANNELS: usize = 7;
/// Coupling channel index (`CPL_CH`).
pub const CPL_CH: usize = 0;
/// Maximum number of coefficients per channel and block (`AC3_MAX_COEFS`).
pub const AC3_MAX_COEFS: usize = 256;
/// Samples per channel in one audio block (`AC3_BLOCK_SIZE`).
pub const AC3_BLOCK_SIZE: usize = 256;
/// Audio blocks in a full AC-3 frame (`AC3_MAX_BLOCKS`).
pub const AC3_MAX_BLOCKS: usize = 6;
/// Samples per channel in a full frame (`AC3_FRAME_SIZE`).
pub const AC3_FRAME_SIZE: usize = AC3_MAX_BLOCKS * 256;
/// Transform window size (`AC3_WINDOW_SIZE`).
pub const AC3_WINDOW_SIZE: usize = AC3_BLOCK_SIZE * 2;
/// Number of critical bands (`AC3_CRITICAL_BANDS`).
pub const AC3_CRITICAL_BANDS: usize = 50;
/// Maximum number of coupling bands (`AC3_MAX_CPL_BANDS`).
pub const AC3_MAX_CPL_BANDS: usize = 18;
/// Sample rate code that selects the reduced E-AC-3 rates (`EAC3_SR_CODE_REDUCED`).
pub const EAC3_SR_CODE_REDUCED: u8 = 3;

/// Gain +3 dB (`LEVEL_PLUS_3DB`).
pub const LEVEL_PLUS_3DB: f32 = std::f64::consts::SQRT_2 as f32;
/// Gain +1.5 dB (`LEVEL_PLUS_1POINT5DB`).
pub const LEVEL_PLUS_1POINT5DB: f32 = 1.1892071150027209_f64 as f32;
/// Gain -1.5 dB (`LEVEL_MINUS_1POINT5DB`).
pub const LEVEL_MINUS_1POINT5DB: f32 = 0.8408964152537145_f64 as f32;
/// Gain -3 dB (`LEVEL_MINUS_3DB`).
pub const LEVEL_MINUS_3DB: f32 = std::f64::consts::FRAC_1_SQRT_2 as f32;
/// Gain -4.5 dB (`LEVEL_MINUS_4POINT5DB`).
pub const LEVEL_MINUS_4POINT5DB: f32 = 0.5946035575013605_f64 as f32;
/// Gain -6 dB (`LEVEL_MINUS_6DB`).
pub const LEVEL_MINUS_6DB: f32 = 0.5;
/// Gain -9 dB (`LEVEL_MINUS_9DB`).
pub const LEVEL_MINUS_9DB: f32 = 0.3535533905932738_f64 as f32;
/// Gain zero (`LEVEL_ZERO`).
pub const LEVEL_ZERO: f32 = 0.0;
/// Gain one (`LEVEL_ONE`).
pub const LEVEL_ONE: f32 = 1.0;

/// Exponent strategy: reuse the previous block's exponents (`EXP_REUSE`).
pub const EXP_REUSE: u8 = 0;
/// Exponent strategy: new exponents (`EXP_NEW`).
pub const EXP_NEW: u8 = 1;
/// Exponent strategy D15 (`EXP_D15`).
pub const EXP_D15: u8 = 1;
/// Exponent strategy D25 (`EXP_D25`).
pub const EXP_D25: u8 = 2;
/// Exponent strategy D45 (`EXP_D45`).
pub const EXP_D45: u8 = 3;

/// Delta bit allocation strategy (`AC3DeltaStrategy`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeltaStrategy {
    /// Reuse the previous delta allocation (`DBA_REUSE`).
    Reuse,
    /// New delta allocation (`DBA_NEW`).
    New,
    /// No delta allocation (`DBA_NONE`).
    None,
    /// Reserved (`DBA_RESERVED`).
    Reserved,
}

impl DeltaStrategy {
    /// The strategy for a 2-bit code from the bit stream (always `Some` for 0..=3).
    pub fn from_code(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::Reuse),
            1 => Some(Self::New),
            2 => Some(Self::None),
            3 => Some(Self::Reserved),
            _ => None,
        }
    }
}

/// Channel mode, the audio coding mode `acmod` (`AC3ChannelMode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelMode {
    /// 1+1: two independent mono programs (`AC3_CHMODE_DUALMONO`).
    DualMono,
    /// 1/0: C (`AC3_CHMODE_MONO`).
    Mono,
    /// 2/0: L R (`AC3_CHMODE_STEREO`).
    Stereo,
    /// 3/0: L C R (`AC3_CHMODE_3F`).
    ThreeFront,
    /// 2/1: L R S (`AC3_CHMODE_2F1R`).
    TwoFrontOneRear,
    /// 3/1: L C R S (`AC3_CHMODE_3F1R`).
    ThreeFrontOneRear,
    /// 2/2: L R SL SR (`AC3_CHMODE_2F2R`).
    TwoFrontTwoRear,
    /// 3/2: L C R SL SR (`AC3_CHMODE_3F2R`).
    ThreeFrontTwoRear,
}

impl ChannelMode {
    /// The mode for a 3-bit `acmod` (`None` above 7).
    pub fn from_code(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::DualMono),
            1 => Some(Self::Mono),
            2 => Some(Self::Stereo),
            3 => Some(Self::ThreeFront),
            4 => Some(Self::TwoFrontOneRear),
            5 => Some(Self::ThreeFrontOneRear),
            6 => Some(Self::TwoFrontTwoRear),
            7 => Some(Self::ThreeFrontTwoRear),
            _ => None,
        }
    }

    /// The 3-bit `acmod` value.
    pub fn code(self) -> u8 {
        match self {
            Self::DualMono => 0,
            Self::Mono => 1,
            Self::Stereo => 2,
            Self::ThreeFront => 3,
            Self::TwoFrontOneRear => 4,
            Self::ThreeFrontOneRear => 5,
            Self::TwoFrontTwoRear => 6,
            Self::ThreeFrontTwoRear => 7,
        }
    }
}

/// Dolby Surround mode (`AC3DolbySurroundMode`), a 2-bit code: 0 not indicated, 1 off, 2 on, 3 reserved.
pub type DolbySurroundMode = u8;
/// Dolby Surround mode: not indicated (`AC3_DSURMOD_NOTINDICATED`).
pub const DSURMOD_NOTINDICATED: DolbySurroundMode = 0;
/// Dolby Surround mode: off (`AC3_DSURMOD_OFF`).
pub const DSURMOD_OFF: DolbySurroundMode = 1;
/// Dolby Surround mode: on (`AC3_DSURMOD_ON`).
pub const DSURMOD_ON: DolbySurroundMode = 2;
/// Dolby Surround mode: reserved (`AC3_DSURMOD_RESERVED`).
pub const DSURMOD_RESERVED: DolbySurroundMode = 3;

/// Dolby Surround EX mode (`AC3DolbySurroundEXMode`), a 2-bit code: 0 not indicated, 1 off, 2 on, 3 Pro Logic IIz.
pub type DolbySurroundExMode = u8;
/// Dolby Surround EX mode: not indicated (`AC3_DSUREXMOD_NOTINDICATED`).
pub const DSUREXMOD_NOTINDICATED: DolbySurroundExMode = 0;
/// Dolby Surround EX mode: off (`AC3_DSUREXMOD_OFF`).
pub const DSUREXMOD_OFF: DolbySurroundExMode = 1;
/// Dolby Surround EX mode: on (`AC3_DSUREXMOD_ON`).
pub const DSUREXMOD_ON: DolbySurroundExMode = 2;
/// Dolby Surround EX mode: Pro Logic IIz (`AC3_DSUREXMOD_PLIIZ`).
pub const DSUREXMOD_PLIIZ: DolbySurroundExMode = 3;

/// Dolby Headphone mode (`AC3DolbyHeadphoneMode`), a 2-bit code: 0 not indicated, 1 off, 2 on, 3 reserved.
pub type DolbyHeadphoneMode = u8;
/// Dolby Headphone mode: not indicated (`AC3_DHEADPHONMOD_NOTINDICATED`).
pub const DHEADPHONMOD_NOTINDICATED: DolbyHeadphoneMode = 0;
/// Dolby Headphone mode: off (`AC3_DHEADPHONMOD_OFF`).
pub const DHEADPHONMOD_OFF: DolbyHeadphoneMode = 1;
/// Dolby Headphone mode: on (`AC3_DHEADPHONMOD_ON`).
pub const DHEADPHONMOD_ON: DolbyHeadphoneMode = 2;
/// Dolby Headphone mode: reserved (`AC3_DHEADPHONMOD_RESERVED`).
pub const DHEADPHONMOD_RESERVED: DolbyHeadphoneMode = 3;

/// Preferred stereo downmix mode (`AC3PreferredStereoDownmixMode`), a 2-bit code: 0 not indicated, 1 Lt/Rt, 2 Lo/Ro,
/// 3 Dolby Pro Logic II (reserved in A/52, used by encoders to indicate DPL2).
pub type PreferredStereoDownmixMode = u8;
/// Preferred downmix: not indicated (`AC3_DMIXMOD_NOTINDICATED`).
pub const DMIXMOD_NOTINDICATED: PreferredStereoDownmixMode = 0;
/// Preferred downmix: Lt/Rt (`AC3_DMIXMOD_LTRT`).
pub const DMIXMOD_LTRT: PreferredStereoDownmixMode = 1;
/// Preferred downmix: Lo/Ro (`AC3_DMIXMOD_LORO`).
pub const DMIXMOD_LORO: PreferredStereoDownmixMode = 2;
/// Preferred downmix: Dolby Pro Logic II (`AC3_DMIXMOD_DPLII`).
pub const DMIXMOD_DPLII: PreferredStereoDownmixMode = 3;

/// E-AC-3 frame type (`EAC3FrameType`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Eac3FrameType {
    /// Independent substream (`EAC3_FRAME_TYPE_INDEPENDENT`).
    Independent,
    /// Dependent substream (`EAC3_FRAME_TYPE_DEPENDENT`).
    Dependent,
    /// AC-3 bit stream converted to E-AC-3, also what a plain AC-3 frame is reported as (`EAC3_FRAME_TYPE_AC3_CONVERT`).
    Ac3Convert,
    /// Reserved (`EAC3_FRAME_TYPE_RESERVED`).
    Reserved,
}

impl Eac3FrameType {
    /// The frame type for a 2-bit code (`None` above 3).
    pub fn from_code(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::Independent),
            1 => Some(Self::Dependent),
            2 => Some(Self::Ac3Convert),
            3 => Some(Self::Reserved),
            _ => None,
        }
    }
}
