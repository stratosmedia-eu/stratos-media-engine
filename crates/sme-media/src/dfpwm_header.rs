// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2002 Fabrice Bellard
// Copyright (c) 2022 Jack Bruienne
// Copyright (c) Stratos Contributors. Modified: ported the raw DFPWM stream declaration (sample rate and channel defaults, block align, bit rate) to Rust, 2026-11-01.
// Derived from: ffmpeg/libavformat/dfpwmdec.c @ 1041abdc962f

//! The raw DFPWM stream declaration: what `dfpwm_read_header` (`libavformat/dfpwmdec.c`) sets for a `.dfpwm` file
//! whose sample rate and channels come from the caller. **Not wired** into `sme probe` yet.
//!
//! A raw DFPWM file has no header and no magic, so there is no probe score: the caller passes the rate and the channels,
//! which the reader takes from its `sample_rate` and `ch_layout` options (defaults 48000 and mono). The codec is `dfpwm`
//! with one bit per sample and block align 1; the bit rate is the sample rate times the channels. Packets are not read here.
//!
//! Differences to the reader: the option ranges are checked here. The reader refuses sample rate 0 and any value above
//! `INT_MAX` (AVOption range), and a channel layout with no channels; [`header`] returns [`InvalidOption`] for the same
//! inputs. A rate of 2147483647 is accepted by both.

/// Sample rate the reader uses when the option is not given (`{.i64 = 48000}`).
pub const DEFAULT_SAMPLE_RATE: u32 = 48_000;
/// Channels the reader uses when the option is not given (`ch_layout` "mono").
pub const DEFAULT_CHANNELS: u32 = 1;
/// Bits per coded sample: DFPWM codes one bit per sample.
pub const BITS_PER_SAMPLE: u32 = 1;
/// Block align the reader sets.
pub const BLOCK_ALIGN: u32 = 1;
/// The largest sample rate the option accepts (`INT_MAX`).
pub const MAX_SAMPLE_RATE: u32 = i32::MAX as u32;

/// Why the option values were refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InvalidOption {
    /// The sample rate is 0 or above [`MAX_SAMPLE_RATE`].
    SampleRate,
    /// The channel count is 0, or the bit rate does not fit in 64 bits.
    Channels,
}

/// The stream the reader declares for one sample rate and channel count.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DfpwmStream {
    /// Codec name, `dfpwm`.
    pub codec_name: &'static str,
    /// Sample rate in Hz; also the denominator of the time base.
    pub sample_rate: u32,
    /// Channels.
    pub channels: u32,
    /// Bits per coded sample: [`BITS_PER_SAMPLE`].
    pub bits_per_coded_sample: u32,
    /// Block align: [`BLOCK_ALIGN`].
    pub block_align: u32,
    /// Bit rate: `sample_rate * channels * BITS_PER_SAMPLE`.
    pub bit_rate: u64,
}

/// The stream declaration for `sample_rate` and `channels` (`dfpwm_read_header`).
///
/// # Errors
///
/// [`InvalidOption::SampleRate`] when `sample_rate` is 0 or above [`MAX_SAMPLE_RATE`]; [`InvalidOption::Channels`] when
/// `channels` is 0 or the bit rate overflows.
pub fn header(sample_rate: u32, channels: u32) -> Result<DfpwmStream, InvalidOption> {
    if sample_rate == 0 || sample_rate > MAX_SAMPLE_RATE {
        return Err(InvalidOption::SampleRate);
    }
    if channels == 0 {
        return Err(InvalidOption::Channels);
    }
    let bit_rate = u64::from(sample_rate)
        .checked_mul(u64::from(channels))
        .and_then(|v| v.checked_mul(u64::from(BITS_PER_SAMPLE)))
        .ok_or(InvalidOption::Channels)?;
    Ok(DfpwmStream {
        codec_name: "dfpwm",
        sample_rate,
        channels,
        bits_per_coded_sample: BITS_PER_SAMPLE,
        block_align: BLOCK_ALIGN,
        bit_rate,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_the_reader() {
        // ffprobe on a reference-written mono file read with the defaults: sample_rate=48000, channels=1, bit_rate=48000
        let stream = header(DEFAULT_SAMPLE_RATE, DEFAULT_CHANNELS).unwrap();
        assert_eq!(stream.codec_name, "dfpwm");
        assert_eq!(stream.bit_rate, 48_000);
        assert_eq!(stream.bits_per_coded_sample, 1);
        assert_eq!(stream.block_align, 1);
    }

    #[test]
    fn stereo_8k_matches_the_reference() {
        // ffprobe with -sample_rate 8000 -ch_layout stereo: channels=2, bit_rate=16000
        let stream = header(8_000, 2).unwrap();
        assert_eq!(stream.channels, 2);
        assert_eq!(stream.bit_rate, 16_000);
    }

    #[test]
    fn option_ranges_match_the_reader() {
        // The reference refuses sample rate 0 and -1 (out of range), accepts INT_MAX, refuses ch_layout 0.
        assert_eq!(header(0, 1), Err(InvalidOption::SampleRate));
        assert_eq!(header(MAX_SAMPLE_RATE + 1, 1), Err(InvalidOption::SampleRate));
        assert!(header(MAX_SAMPLE_RATE, 1).is_ok());
        assert_eq!(header(48_000, 0), Err(InvalidOption::Channels));
    }

    #[test]
    fn five_point_one_bit_rate() {
        // ffprobe -ch_layout 5.1 on the reference file: channels=6, bit_rate=288000
        assert_eq!(header(48_000, 6).unwrap().bit_rate, 288_000);
    }

    proptest::proptest! {
        #[test]
        fn bit_rate_is_rate_times_channels(rate in 1u32..=MAX_SAMPLE_RATE, channels in 1u32..=64) {
            let stream = header(rate, channels).unwrap();
            assert_eq!(stream.bit_rate, u64::from(rate) * u64::from(channels));
        }
    }
}
