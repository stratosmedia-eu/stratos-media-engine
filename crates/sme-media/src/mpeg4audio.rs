// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2008 Baptiste Coudurier <baptiste.coudurier@free.fr>
// Copyright (c) 2009 Alex Converse <alex.converse@gmail.com>
// Copyright (c) 2005-2006 Oded Shimon ( ods15 ods15 dyndns org )
// Copyright (c) 2006-2007 Maxim Gavrilov ( maxim.gavrilov gmail com )
// Copyright (c) 2008-2013 Alex Converse <alex.converse@gmail.com>
// Copyright (c) 2008-2010 Paul Kendall <paul@kcbbs.gen.nz>
// Copyright (c) 2010 Janne Grunau <janne-libav@jannau.net>
// Copyright (c) 2013 MIPS Technologies, Inc., California.
// Derived from: ffmpeg/libavcodec/mpeg4audio.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/mpeg4audio.h @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/mpeg4audio_sample_rates.h @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/profiles.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/aac/aacdec.c @ 1041abdc962f
// Copyright (c) 2008 Baptiste Coudurier <baptiste.coudurier@free.fr>
// Copyright (c) 2009 Alex Converse <alex.converse@gmail.com>
// Copyright (c) 2005-2006 Oded Shimon ( ods15 ods15 dyndns org )
// Copyright (c) 2006-2007 Maxim Gavrilov ( maxim.gavrilov gmail com )
// Copyright (c) 2008-2013 Alex Converse <alex.converse@gmail.com>
// Copyright (c) 2008-2010 Paul Kendall <paul@kcbbs.gen.nz>
// Copyright (c) 2010      Janne Grunau <janne-libav@jannau.net>
// Copyright (c) 2013
//      MIPS Technologies, Inc., California.
// Copyright (c) Stratos Contributors. Modified: ported to Rust, checked ASC bit reader, 2026-10-23.
//! Bounded MPEG-4 AudioSpecificConfig header inspection, without audio decoding.
use crate::malformed::Malformed;
// ASC is extradata: bound the bit-by-bit extension search to 64 KiB.
const MAX_CONFIG_BYTES: usize = 65_536;
const RATES: [u32; 13] = [
    96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000, 7350,
];
const CHANNELS: [u32; 15] = [0, 1, 2, 3, 4, 5, 6, 8, 0, 0, 0, 7, 8, 24, 8];
/// Configuration header; `None` for SBR/PS means implicit, as FFmpeg's -1.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioSpecificConfig {
    /// Core audio object type, after any SBR wrapper.
    pub object_type: u32,
    /// Original signalled object type (used by RFC 6381).
    pub signalled_object_type: u32,
    /// Core frequency index (15 denotes an explicit rate).
    pub sampling_index: u32,
    /// Core sampling frequency in Hz.
    pub sample_rate: u32,
    /// MPEG-4 channel configuration; zero means a separate program config.
    pub channel_configuration: u32,
    /// Channels given by the header's table, or zero for an unresolved program config.
    pub channels: u32,
    /// Spectral band replication signalling.
    pub sbr: Option<bool>,
    /// Parametric stereo signalling.
    pub ps: Option<bool>,
    /// Extension object type, if present.
    pub extension_object_type: Option<u32>,
    /// Extension sampling index, if present.
    pub extension_sampling_index: Option<u32>,
    /// Extension frequency in Hz, if present.
    pub extension_sample_rate: Option<u32>,
    /// Extension channel configuration for ER BSAC.
    pub extension_channel_configuration: Option<u32>,
    /// GA/ELD frameLengthFlag, when present in the inspected header.
    pub frame_length_short: Option<bool>,
}
/// The layout name of an AAC `AudioSpecificConfig`'s channel configuration 1 to 7 (`ff_mpeg4audio_channels` and the
/// default layouts of `libavcodec/aac/aacdec.c`, measured on the reference: 3 channels are `3.0`, 4 are `4.0`, 5 are
/// `5.0`, 6 are `5.1`, 7 are `7.1` (8 channels)); `None` for configuration 0 (a program config element) or a config
/// that cannot be read.: the count's default (`2.1`, `6.1`) was printed before.
pub fn ffprobe_layout(config: &[u8]) -> Option<&'static str> {
    Some(match parse(config).ok()?.channel_configuration {
        1 => "mono",
        2 => "stereo",
        3 => "3.0",
        4 => "4.0",
        5 => "5.0",
        6 => "5.1",
        7 => "7.1",
        _ => return None,
    })
}

impl AudioSpecificConfig {
    /// FFprobe profile text, if the header identifies a known AAC profile.
    pub fn profile_name(&self) -> Option<&'static str> {
        if self.ps == Some(true) {
            return Some("HE-AACv2");
        }
        if self.sbr == Some(true) {
            return Some("HE-AAC");
        }
        match self.object_type {
            1 => Some("Main"),
            2 => Some("LC"),
            3 => Some("SSR"),
            4 => Some("LTP"),
            23 => Some("LD"),
            39 => Some("ELD"),
            42 => Some("xHE-AAC"),
            _ => None,
        }
    }
    /// RFC 6381 codec string, retaining an explicitly signalled SBR/PS object type.
    pub fn rfc6381_codec(&self) -> String {
        format!("mp4a.40.{}", self.signalled_object_type)
    }
}
#[derive(Clone)]
struct Bits<'a> {
    bytes: &'a [u8],
    bit: usize,
}
impl Bits<'_> {
    fn error(&self, reason: &'static str) -> Malformed {
        Malformed::new((self.bit / 8) as u64, reason)
    }
    fn remaining(&self) -> usize {
        self.bytes.len() * 8 - self.bit
    }
    fn read(&mut self, count: usize) -> Result<u32, Malformed> {
        if count > self.remaining() {
            return Err(self.error("truncated audio config"));
        }
        let mut value = 0;
        for _ in 0..count {
            let byte = self
                .bytes
                .get(self.bit / 8)
                .ok_or_else(|| self.error("truncated audio config"))?;
            value = (value << 1) | u32::from((byte >> (7 - self.bit % 8)) & 1);
            self.bit += 1;
        }
        Ok(value)
    }
    fn peek(&self, count: usize) -> Result<u32, Malformed> {
        self.clone().read(count)
    }
    fn object(&mut self) -> Result<u32, Malformed> {
        let mut object = self.read(5)?;
        if object == 31 {
            object = 32 + self.read(6)?;
        }
        if object == 0 {
            return Err(self.error("zero audio object type"));
        }
        Ok(object)
    }
    fn rate(&mut self) -> Result<(u32, u32), Malformed> {
        let index = self.read(4)?;
        let rate = if index == 15 {
            self.read(24)?
        } else {
            *RATES
                .get(index as usize)
                .ok_or_else(|| self.error("reserved sampling index"))?
        };
        if rate == 0 {
            return Err(self.error("zero sample rate"));
        }
        Ok((index, rate))
    }
    fn channel(&mut self) -> Result<u32, Malformed> {
        let channel = self.read(4)?;
        if channel > 14 {
            return Err(self.error("invalid channel configuration"));
        }
        Ok(channel)
    }
}
/// Reads the header and optional sync extension. Program config elements are not decoded.
/// ALS is validated through its sample rate, sample count and channel count fields.
pub fn parse(bytes: &[u8]) -> Result<AudioSpecificConfig, Malformed> {
    if bytes.len() > MAX_CONFIG_BYTES {
        return Err(Malformed::new(0, "audio config exceeds limit"));
    }
    let mut b = Bits { bytes, bit: 0 };
    let signalled_object_type = b.object()?;
    let (sampling_index, sample_rate) = b.rate()?;
    let channel_configuration = b.channel()?;
    let channels = *CHANNELS
        .get(channel_configuration as usize)
        .ok_or_else(|| b.error("invalid channels"))?;
    let mut c = AudioSpecificConfig {
        object_type: signalled_object_type,
        signalled_object_type,
        sampling_index,
        sample_rate,
        channel_configuration,
        channels,
        sbr: None,
        ps: None,
        extension_object_type: None,
        extension_sampling_index: None,
        extension_sample_rate: None,
        extension_channel_configuration: None,
        frame_length_short: None,
    };
    // Match FFmpeg's MP3onMP4 exception for object 29, using checked lookahead.
    let ps_wrapper = signalled_object_type == 29 && !(b.peek(3)? & 3 != 0 && b.peek(9)? & 63 == 0);
    if signalled_object_type == 5 || ps_wrapper {
        c.ps = if ps_wrapper { Some(true) } else { None };
        c.sbr = Some(true);
        c.extension_object_type = Some(5);
        let (index, rate) = b.rate()?;
        c.extension_sampling_index = Some(index);
        c.extension_sample_rate = Some(rate);
        c.object_type = b.object()?;
        if c.object_type == 22 {
            c.extension_channel_configuration = Some(b.channel()?);
        }
    }
    if c.object_type == 36 {
        b.read(5)?;
        if b.peek(24)? != 0x00414c53 {
            b.read(24)?;
        }
        if b.read(32)? != 0x414c5300 {
            return Err(b.error("invalid ALS signature"));
        }
        c.sample_rate = b.read(32)?;
        if c.sample_rate == 0 || c.sample_rate > i32::MAX as u32 {
            return Err(b.error("invalid ALS sample rate"));
        }
        b.read(32)?;
        c.channel_configuration = 0;
        c.channels = b.read(16)? + 1;
    } else if matches!(c.object_type, 1..=4 | 6 | 7 | 17 | 19..=23) {
        c.frame_length_short = Some(b.read(1)? != 0);
        if b.read(1)? != 0 {
            b.read(14)?;
        }
        b.read(1)?; // extensionFlag; this is header inspection, not a GA decoder.
    } else if c.object_type == 39 {
        c.frame_length_short = Some(b.read(1)? != 0);
    }
    if c.extension_object_type != Some(5) {
        // FFmpeg scans while more than 15 bits are left (`get_bits_left(gb) > 15`) and never fails on what follows the
        // sync marker: a cut extension leaves the base config as read so far.
        while b.remaining() > 15 {
            if b.peek(11)? != 0x2b7 {
                b.read(1)?;
                continue;
            }
            b.read(11)?;
            let mut ext = c.clone();
            if sync_extension(&mut b, &mut ext).is_ok() {
                c = ext;
            }
            break;
        }
    }
    if c.sbr == Some(false) || (c.ps.is_none() && c.object_type != 2) || c.channels & !1 != 0 {
        c.ps = Some(false);
    }
    Ok(c)
}
/// The sync extension after its `0x2b7` marker (`mpeg4audio.c` `ff_mpeg4audio_get_config_gb`, the `while` loop).
fn sync_extension(b: &mut Bits<'_>, c: &mut AudioSpecificConfig) -> Result<(), Malformed> {
    let object = b.object()?;
    c.extension_object_type = Some(object);
    if object == 5 {
        c.sbr = Some(b.read(1)? != 0);
        if c.sbr == Some(true) {
            let (index, rate) = b.rate()?;
            c.extension_sampling_index = Some(index);
            c.extension_sample_rate = Some(rate);
            if rate == c.sample_rate {
                c.sbr = None;
            }
        }
    }
    if b.remaining() > 11 && b.peek(11)? == 0x548 {
        b.read(11)?;
        c.ps = Some(b.read(1)? != 0);
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    /// ffprobe names the layout from the channel configuration (measured on the reference decoder), and leaves
    /// a program config element (configuration 0) to the bitstream.
    #[test]
    fn ffprobe_layout_follows_the_channel_configuration() {
        // AAC-LC, 48 kHz (index 3), configuration n: 00010 0011 nnnn 000.
        let config = |n: u16| ((2u16 << 11) | (3 << 7) | (n << 3)).to_be_bytes();
        for (n, name) in [
            (1, "mono"),
            (2, "stereo"),
            (3, "3.0"),
            (4, "4.0"),
            (5, "5.0"),
            (6, "5.1"),
            (7, "7.1"),
        ] {
            assert_eq!(ffprobe_layout(&config(n)), Some(name), "{n}");
        }
        assert_eq!(ffprobe_layout(&config(0)), None);
        assert_eq!(ffprobe_layout(&[]), None);
    }

    #[test]
    fn limits_and_invalid_base_fields() {
        for bytes in [&[0, 0][..], &[0x16, 0x90], &[0x12, 0x78]] {
            assert!(parse(bytes).is_err());
        }
        assert!(parse(&vec![0; MAX_CONFIG_BYTES + 1]).is_err());
    }
    proptest::proptest! {
        #[test]
        fn random_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = parse(&bytes);
        }
    }
}
