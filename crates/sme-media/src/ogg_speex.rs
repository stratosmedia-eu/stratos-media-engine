// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2008  Reimar Döffinger
// Copyright 2002-2008  Xiph.org Foundation
// Copyright 2002-2008  Jean-Marc Valin
// Copyright 2005-2007  Analog Devices Inc.
// Copyright 2005-2008  Commonwealth Scientific and Industrial Research Organisation (CSIRO)
// Copyright 1993, 2002, 2006 David Rowe
// Copyright 2003       EpicGames
// Copyright 1992-1994  Jutta Degener, Carsten Bormann
// Copyright (c) Stratos Contributors. Modified: ported Ogg Speex header, granule rules, and decoder extradata checks (TAIL-07), 2026-11-01, 2026-11-14.
// Derived from: ffmpeg/libavformat/oggparsespeex.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/speexdec.c @ 1041abdc962f

// MIT license notice from oggparsespeex.c:
// Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated
// documentation files (the "Software"), to deal in the Software without restriction, including without limitation the
// rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and to permit
// persons to whom the Software is furnished to do so, subject to the following conditions:
// The above copyright notice and this permission notice shall be included in all copies or substantial portions of the
// Software. THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT
// LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL
// THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT,
// TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
// SOFTWARE.
//
// BSD-3-Clause notice from speexdec.c:
// Redistribution and use in source and binary forms, with or without modification, are permitted provided that the
// following conditions are met:
// - Redistributions of source code must retain the above copyright notice, this list of conditions and the following
// disclaimer.
// - Redistributions in binary form must reproduce the above copyright notice, this list of conditions and the following
// disclaimer in the documentation and/or other materials provided with the distribution.
// - Neither the name of the Xiph.org Foundation nor the names of its contributors may be used to endorse or promote
// products derived from this software without specific prior written permission.
// THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS ``AS IS'' AND ANY EXPRESS OR IMPLIED WARRANTIES,
// INCLUDING, BUT NOT LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
// DISCLAIMED. IN NO EVENT SHALL THE FOUNDATION OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL,
// EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS
// OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN
// CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE OF THIS
// SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.

//! The Ogg Speex identification header and the granule rules of `speex_packet` (`libavformat/oggparsespeex.c`),
//! together with the decoder extradata checks of `parse_speex_extradata` (`libavcodec/speexdec.c`, TAIL-07).
//!
//! The first packet starts with `Speex   `; its fields are little-endian 32-bit words: the rate at 36, the channel count at
//! 48 (mono or stereo only), the frame size at 56 and the frames per packet at 64. The packet size in samples is the frame
//! size times the frames per packet (zero frames keeps the frame size). The whole first packet is kept as extradata.
//! The second packet is the Vorbis-style comment block, which the reader parses for tags.
//!
//! Page timing: a page's packets are the lacing values below 255. The first packet's position is the page granule minus
//! `packet_size * packets`, and the final packet's duration is the granule minus the previous packet's position minus
//! `packet_size * (packets - 1)`.

use crate::malformed::{Malformed, Result};

/// The magic at the start of the identification packet (`ff_speex_codec.magic`).
pub const MAGIC: &[u8; 8] = b"Speex   ";
/// The smallest identification packet the reader accepts (`os->psize < 68`).
const MIN_HEADER_BYTES: usize = 68;
/// Largest `packet_size * frames_per_packet` the reader accepts: `INT32_MAX / 256`.
const MAX_PACKET_SAMPLES: i64 = i32::MAX as i64 / 256;

/// What the reader makes of the Speex identification packet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpeexHeader {
    /// Sample rate in Hz, positive.
    pub sample_rate: u32,
    /// Channel count: 1 or 2.
    pub channels: u32,
    /// Samples per Ogg packet: frame size times frames per packet (zero frames keeps the frame size).
    pub packet_samples: i64,
    /// The whole identification packet, kept as extradata.
    pub extra_data: Vec<u8>,
}

/// Whether a packet starts with the Speex magic.
pub fn is_speex_packet(packet: &[u8]) -> bool {
    packet.get(..MAGIC.len()) == Some(&MAGIC[..])
}

/// Reads the little-endian 32-bit word at `at` as the reader's C `int`.
fn word(packet: &[u8], at: usize) -> Result<i32> {
    let bytes = packet
        .get(at..at + 4)
        .ok_or_else(|| Malformed::new(at as u64, "speex packet too small"))?;
    Ok(i32::from_le_bytes(
        bytes
            .try_into()
            .map_err(|_| Malformed::new(at as u64, "speex packet too small"))?,
    ))
}

/// Parses the identification packet (the first packet of the stream).
///
/// # Errors
///
/// [`Malformed`] when the packet is shorter than 68 bytes, the sample rate is not positive, the channel count is not 1 or 2,
/// the frame size or frames per packet is negative, or their product exceeds [`MAX_PACKET_SAMPLES`].
pub fn parse_identification(packet: &[u8]) -> Result<SpeexHeader> {
    if packet.len() < MIN_HEADER_BYTES {
        return Err(Malformed::new(packet.len() as u64, "speex packet too small").into());
    }
    let rate = word(packet, 36)?;
    if rate <= 0 {
        return Err(Malformed::new(36, "speex sample rate is not positive").into());
    }
    let channels = word(packet, 48)?;
    if !(1..=2).contains(&channels) {
        return Err(Malformed::new(48, "speex channel count is not mono or stereo").into());
    }
    let frame_size = word(packet, 56)?;
    let frames_per_packet = word(packet, 64)?;
    if frame_size < 0 || frames_per_packet < 0 {
        return Err(Malformed::new(56, "speex frame size or frames per packet is negative").into());
    }
    let mut packet_samples = i64::from(frame_size);
    if frames_per_packet != 0 {
        packet_samples *= i64::from(frames_per_packet);
    }
    if packet_samples > MAX_PACKET_SAMPLES {
        return Err(Malformed::new(56, "speex packet size out of range").into());
    }
    Ok(SpeexHeader {
        sample_rate: rate as u32,
        channels: channels as u32,
        packet_samples,
        extra_data: packet.to_vec(),
    })
}

/// The number of packets on a page: lacing values below 255 (`ogg_page_packets`).
pub fn packets_on_page(segments: &[u8]) -> usize {
    segments.iter().filter(|&&s| s < 255).count()
}

/// The position of the first packet on a page: `granule - packet_size * packets` (`speex_packet`, "first packet").
///
/// Returns `None` when the arithmetic leaves the `i64` range.
pub fn first_packet_position(granule: u64, packet_samples: i64, packets: usize) -> Option<i64> {
    let granule = i64::try_from(granule).ok()?;
    let packets = i64::try_from(packets).ok()?;
    granule.checked_sub(packet_samples.checked_mul(packets)?)
}

/// The duration of the final packet of the last page: `granule - last_pts - packet_size * (packets - 1)`
/// (`speex_packet`, "final packet duration"). `None` when the arithmetic leaves the `i64` range or `packets` is zero.
pub fn final_packet_duration(granule: u64, last_pts: i64, packet_samples: i64, packets: usize) -> Option<i64> {
    let granule = i64::try_from(granule).ok()?;
    let before = i64::try_from(packets.checked_sub(1)?).ok()?;
    granule
        .checked_sub(last_pts)?
        .checked_sub(packet_samples.checked_mul(before)?)
}

/// Decoder-side fields validated by `parse_speex_extradata` (`libavcodec/speexdec.c`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpeexDecoderInfo {
    /// Positive nominal bit rate from offset 52 of the identification packet, if stated (`s->bitrate > 0`).
    pub bit_rate: Option<u64>,
}

/// Validates the 80+ byte identification packet against FFmpeg's Speex decoder rules (`speex_decode_init` +
/// `parse_speex_extradata`, `libavcodec/speexdec.c`).
///
/// # Errors
///
/// [`Malformed`] when the packet is shorter than 80 bytes or fails the decoder's `rate`, `mode`, `bitstream_version`,
/// `nb_channels`, `frame_size`, or `frames_per_packet` bounds.
pub fn parse_decoder_extradata(packet: &[u8]) -> Result<SpeexDecoderInfo> {
    if packet.len() < 80 {
        return Err(Malformed::new(packet.len() as u64, "speex extradata shorter than 80 bytes").into());
    }
    if !packet.starts_with(MAGIC) {
        return Err(Malformed::new(0, "speex magic missing").into());
    }
    let rate = word(packet, 36)?;
    if rate <= 0 {
        return Err(Malformed::new(36, "speex decoder rate is not positive").into());
    }
    let mode = word(packet, 40)?;
    if !(0..3).contains(&mode) {
        return Err(Malformed::new(40, "speex mode outside 0..=2").into());
    }
    let bitstream_version = word(packet, 44)?;
    if bitstream_version != 4 {
        return Err(Malformed::new(44, "speex bitstream_version is not 4").into());
    }
    let channels = word(packet, 48)?;
    if !(1..=2).contains(&channels) {
        return Err(Malformed::new(48, "speex decoder channels outside 1..=2").into());
    }
    let bitrate = word(packet, 52)?;
    let frame_size = word(packet, 56)?;
    let shift = u32::from(mode > 1);
    if frame_size < (160 << shift) || frame_size > (i32::MAX >> shift) {
        return Err(Malformed::new(56, "speex decoder frame_size out of range").into());
    }
    let capped_frame = (frame_size << shift).min(160 << mode);
    let frames_per_packet = word(packet, 64)?;
    if frames_per_packet <= 0 || frames_per_packet > 64 || frames_per_packet >= i32::MAX / channels / capped_frame {
        return Err(Malformed::new(64, "speex decoder frames_per_packet out of range").into());
    }
    Ok(SpeexDecoderInfo {
        bit_rate: u64::try_from(bitrate).ok().filter(|&r| r > 0),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 80-byte identification packet with the given fields.
    fn ident(rate: i32, channels: i32, frame: i32, frames_per_packet: i32) -> Vec<u8> {
        let mut p = MAGIC.to_vec();
        p.extend_from_slice(b"1.2rc1".as_slice());
        p.resize(28, 0);
        let words = [1, 80, rate, 1, 4, channels, -1, frame, 0, frames_per_packet, 0, 0, 0];
        for w in words {
            p.extend_from_slice(&w.to_le_bytes());
        }
        p
    }

    #[test]
    fn narrowband_header_gives_the_reference_rate_and_packet_size() {
        // ffprobe on the hand-built file: codec_name=speex sample_rate=8000 channels=1 packet duration=160
        let header = parse_identification(&ident(8000, 1, 160, 1)).unwrap();
        assert_eq!(header.sample_rate, 8000);
        assert_eq!(header.channels, 1);
        assert_eq!(header.packet_samples, 160);
        assert_eq!(header.extra_data.len(), 80);
    }

    #[test]
    fn frames_per_packet_multiplies_the_frame_size() {
        // ffprobe: sample_rate=16000 channels=2 packet duration=640 (320 * 2)
        let header = parse_identification(&ident(16000, 2, 320, 2)).unwrap();
        assert_eq!(header.packet_samples, 640);
        assert_eq!(header.channels, 2);
    }

    #[test]
    fn zero_frames_per_packet_keeps_the_frame_size() {
        assert_eq!(
            parse_identification(&ident(8000, 1, 160, 0)).unwrap().packet_samples,
            160
        );
    }

    #[test]
    fn bad_fields_are_malformed() {
        assert!(parse_identification(&ident(0, 1, 160, 1)).is_err());
        assert!(parse_identification(&ident(8000, 3, 160, 1)).is_err());
        assert!(parse_identification(&ident(8000, 0, 160, 1)).is_err());
        assert!(parse_identification(&ident(8000, 1, -160, 1)).is_err());
        assert!(parse_identification(&ident(8000, 1, 160, i32::MAX)).is_err());
        assert!(parse_identification(&ident(8000, 1, 160, 1)[..67]).is_err());
    }

    #[test]
    fn page_timing_matches_the_reader_arithmetic() {
        // The hand-built file: five 160-sample packets on one page with granule 800 (duration_ts=800 in ffprobe).
        let lacing = [20u8, 20, 20, 20, 20];
        assert_eq!(packets_on_page(&lacing), 5);
        assert_eq!(first_packet_position(800, 160, 5), Some(0));
        assert_eq!(final_packet_duration(800, 640, 160, 5), Some(800 - 640 - 160 * 4));
        assert_eq!(final_packet_duration(800, 0, 160, 0), None);
        assert_eq!(first_packet_position(u64::MAX, 160, 5), None);
    }

    #[test]
    fn packets_are_counted_by_short_lacing_values() {
        assert_eq!(packets_on_page(&[255, 255, 10]), 1);
        assert_eq!(packets_on_page(&[255, 255, 255]), 0);
    }

    #[test]
    fn decoder_extradata_validates_bitrate_mode_and_frames_per_packet() {
        let mut valid = ident(8000, 1, 160, 1);
        valid[40..44].copy_from_slice(&0_i32.to_le_bytes()); // mode 0 (NB)
        valid[52..56].copy_from_slice(&15000_i32.to_le_bytes());
        assert_eq!(parse_decoder_extradata(&valid).unwrap().bit_rate, Some(15_000));

        // Negative nominal bitrate yields None.
        let vbr = ident(16000, 2, 320, 2);
        assert_eq!(parse_decoder_extradata(&vbr).unwrap().bit_rate, None);

        // frames_per_packet == 0 is accepted by oggparsespeex but rejected by speexdec.
        assert!(parse_decoder_extradata(&ident(8000, 1, 160, 0)).is_err());
        // Packet shorter than 80 bytes fails decoder extradata validation.
        assert!(parse_decoder_extradata(&valid[..79]).is_err());
        // Invalid mode fails.
        let mut bad_mode = valid.clone();
        bad_mode[40..44].copy_from_slice(&3_i32.to_le_bytes());
        assert!(parse_decoder_extradata(&bad_mode).is_err());
    }

    proptest::proptest! {
        #[test]
        fn random_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = is_speex_packet(&bytes);
            let _ = parse_identification(&bytes);
            let _ = parse_decoder_extradata(&bytes);
        }
    }
}
