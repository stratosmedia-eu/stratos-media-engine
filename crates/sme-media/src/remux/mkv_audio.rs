// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2003 Thomas Raivio
// Copyright (c) 2004 Gildas Bazin <gbazin at videolan dot org>
// Copyright (c) 2009 Baptiste Coudurier <baptiste dot coudurier at gmail dot com>
// Copyright (c) 2003 Fabrice Bellard
// Copyright (c) 2003 Michael Niedermayer
// Copyright (c) Stratos Contributors. Modified: ported to Rust, 2026-10-24.
// Derived from: ffmpeg/libavformat/movenc.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/ac3_parser.c @ 1041abdc962f

//! The `ac-3` and `Opus` sample entries of the HLS fMP4 muxer for Matroska input: the muxer builds `dac3` from
//! the first AC-3 packets' sync headers (`handle_eac3`, `mov_write_ac3_tag`) and `dOps` from the track's `OpusHead`
//! (`mov_write_dops_tag`); neither exists as a box in Matroska. The sample entry layout is `mov_write_audio_tag` for MP4.

use crate::ac3_header;
use crate::malformed::{Error, Result};

/// Packets whose headers are looked at for the AC-3 bit rate code (the muxer takes the largest it has seen when it writes
/// the `moov`, which happens after the first fragment's packets).
pub(super) const AC3_PACKETS_SEEN: usize = 32;

/// The largest AC-3 or E-AC-3 packet read for the sample entry: one sync frame is at most 4096 bytes (E-AC-3's 11-bit
/// `frmsiz` counts 16-bit words; AC-3 stops at 3840). A larger packet holds more than one frame, which neither the
/// sample entry nor the timing here handles, so it falls back; the limit also bounds the allocation of the read.
pub(super) const MAX_AC3_PACKET_BYTES: u64 = 4096;

fn boxed(name: &[u8; 4], payload: &[u8]) -> Result<Vec<u8>> {
    let size = u32::try_from(payload.len() + 8).map_err(|_| Error::Unsupported("a box that is too large"))?;
    let mut out = size.to_be_bytes().to_vec();
    out.extend_from_slice(name);
    out.extend_from_slice(payload);
    Ok(out)
}

/// An audio sample entry: version 0, `channels`, 16 bit, the 16-bit `rate` field, then `children`. A channel count or
/// rate that does not fit its 16-bit field is [`Error::Unsupported`].
fn audio_entry(fourcc: &[u8; 4], channels: u32, rate: u32, children: &[u8]) -> Result<Vec<u8>> {
    sized_audio_entry(fourcc, channels, 16, rate, children)
}

/// [`audio_entry`] with its sample size field (`movenc.c` writes FLAC's bits per raw sample there, 16 for the others).
fn sized_audio_entry(fourcc: &[u8; 4], channels: u32, sample_size: u16, rate: u32, children: &[u8]) -> Result<Vec<u8>> {
    let channels = u16::try_from(channels).map_err(|_| Error::Unsupported("channel count"))?;
    let rate = u16::try_from(rate).map_err(|_| Error::Unsupported("sample rate"))?;
    let mut payload = vec![0u8; 6];
    payload.extend_from_slice(&1u16.to_be_bytes()); // data reference index
    payload.extend_from_slice(&[0; 8]); // version, revision, vendor
    payload.extend_from_slice(&channels.to_be_bytes());
    payload.extend_from_slice(&sample_size.to_be_bytes());
    payload.extend_from_slice(&[0; 4]); // compression id, packet size
    payload.extend_from_slice(&rate.to_be_bytes());
    payload.extend_from_slice(&[0; 2]);
    payload.extend_from_slice(children);
    boxed(fourcc, &payload)
}

/// The stand-in `dtsc` entry of a DTS track: the track is always decoded and re-encoded, and the run replaces
/// this entry with the encoder's own before anything is written. A DTS track is never copied.
pub(super) fn dts_stand_in_entry(channels: u32, rate: u32) -> Result<Vec<u8>> {
    audio_entry(b"dtsc", channels, rate, &[])
}

/// An MP3 (`A_MPEG/L3`) `mp4a` entry as `mov_write_esds_tag` writes it for a stream without decoder-specific data:
/// object type `0x6B` (MPEG-1 audio; `0x69` for MPEG-2 rates), stream type audio, buffer size and both bit rates 0 (the
/// run sets them from the stream's rate), the ES descriptor's track ID patched by the caller.
pub(super) fn mp3_entry(channels: u32, rate: u32, object_type: u8) -> Result<Vec<u8>> {
    let descriptor = |tag: u8, body: &[u8]| -> Result<Vec<u8>> {
        let length = u8::try_from(body.len()).map_err(|_| Error::Unsupported("an audio config that is too long"))?;
        let mut out = vec![tag, 0x80, 0x80, 0x80, length];
        out.extend_from_slice(body);
        Ok(out)
    };
    let mut decoder = vec![object_type, 0x15, 0, 0, 0];
    decoder.extend_from_slice(&[0; 8]); // maximum and average bit rate
    let mut es = vec![0, 0, 0]; // ES_ID (set later), flags
    es.extend_from_slice(&descriptor(0x04, &decoder)?);
    es.extend_from_slice(&descriptor(0x06, &[0x02])?);
    let mut esds = vec![0, 0, 0, 0];
    esds.extend_from_slice(&descriptor(0x03, &es)?);
    audio_entry(b"mp4a", channels, rate, &boxed(b"esds", &esds)?)
}

/// An AAC `mp4a` entry for an encoded stream as `mov_write_esds_tag` writes it: object type `0x40`, stream type
/// audio, buffer size and both bit rates 0 (the run sets them from the encoder's rate), the AudioSpecificConfig as the
/// decoder-specific descriptor, the ES descriptor's track ID patched by the caller.
pub(super) fn aac_entry(config: &[u8], channels: u32, rate: u32) -> Result<Vec<u8>> {
    let descriptor = |tag: u8, body: &[u8]| -> Result<Vec<u8>> {
        let length = u8::try_from(body.len()).map_err(|_| Error::Unsupported("an audio config that is too long"))?;
        if length > 0x7F {
            return Err(Error::Unsupported("an audio config that is too long"));
        }
        let mut out = vec![tag, 0x80, 0x80, 0x80, length];
        out.extend_from_slice(body);
        Ok(out)
    };
    let mut decoder = vec![0x40, 0x15, 0, 0, 0];
    decoder.extend_from_slice(&[0; 8]); // maximum and average bit rate
    decoder.extend_from_slice(&descriptor(0x05, config)?);
    let mut es = vec![0, 0, 0]; // ES_ID (set later), flags
    es.extend_from_slice(&descriptor(0x04, &decoder)?);
    es.extend_from_slice(&descriptor(0x06, &[0x02])?);
    let mut esds = vec![0, 0, 0, 0];
    esds.extend_from_slice(&descriptor(0x03, &es)?);
    // mov_write_audio_tag shifts the version-zero MP4 rate until it fits. The full rate
    // remains in the AudioSpecificConfig and the media time scale.
    let mut entry_rate = rate;
    while entry_rate > u32::from(u16::MAX) {
        entry_rate >>= 1;
    }
    audio_entry(b"mp4a", channels, entry_rate, &boxed(b"esds", &esds)?)
}

/// The FLAC `fLaC` entry with its `dfLa` box: the 34 bytes of STREAMINFO from the track's private data (`fLaC`, a block
/// header, the block) as a last metadata block, which is all `mov_write_dfla_tag` writes. Anything else in the private
/// data is [`Error::Unsupported`].
pub(super) fn flac_entry(codec_private: &[u8], channels: u32, rate: u32) -> Result<Vec<u8>> {
    let block = codec_private
        .strip_prefix(b"fLaC")
        .ok_or(Error::Unsupported("a FLAC track without its fLaC header"))?;
    let (head, rest) = block
        .split_at_checked(4)
        .ok_or(Error::Unsupported("a FLAC header that is cut"))?;
    if head.first().map(|b| b & 0x7F) != Some(0) || head.get(1..4) != Some(&[0, 0, 34][..]) {
        return Err(Error::Unsupported("a FLAC header that does not start with STREAMINFO"));
    }
    let info = rest
        .get(..34)
        .ok_or(Error::Unsupported("a FLAC STREAMINFO that is cut"))?;
    // STREAMINFO: 10 bytes of block and frame sizes, 20 bits of rate, 3 of channels, then 5 bits of bits per sample − 1.
    let bits = match (info.get(12), info.get(13)) {
        (Some(high), Some(low)) => (u16::from(high & 1) << 4 | u16::from(low >> 4)) + 1,
        _ => return Err(Error::Unsupported("a FLAC STREAMINFO that is cut")),
    };
    let mut dfla = vec![0, 0, 0, 0, 0x80, 0, 0, 34];
    dfla.extend_from_slice(info);
    sized_audio_entry(b"fLaC", channels, bits, rate, &boxed(b"dfLa", &dfla)?)
}

/// The AC-3 sample entry from the first packets of the track, and the channel count and sample rate it states.
///
/// # Errors
///
/// [`Error::Unsupported`] for a packet that is not a plain AC-3 sync frame (`bsid` above 8 is refused by the muxer too).
pub(super) fn ac3_entry(packets: &[&[u8]]) -> Result<(Vec<u8>, u32)> {
    let first = packets
        .first()
        .ok_or(Error::Unsupported("an AC-3 track without packets"))?;
    let header =
        ac3_header::parse(first).map_err(|_| Error::Unsupported("an AC-3 packet without a readable header"))?;
    if header.bitstream_id > 8 || header.frame_type.is_some() {
        return Err(Error::Unsupported("AC-3 with a bitstream id the muxer does not write"));
    }
    let byte4 = *first.get(4).ok_or(Error::Unsupported("a cut AC-3 packet"))?;
    let byte5 = *first.get(5).ok_or(Error::Unsupported("a cut AC-3 packet"))?;
    let fscod = byte4 >> 6;
    let bsmod = byte5 & 7;
    let mut code = 0u8;
    for packet in packets.iter().take(AC3_PACKETS_SEEN) {
        if let Some(b) = packet.get(4) {
            code = code.max((b & 0x3F) >> 1);
        }
    }
    if code > 18 {
        return Err(Error::Unsupported("an AC-3 bit rate code the muxer refuses"));
    }
    // fscod 2, bsid 5, bsmod 3, acmod 3, lfeon 1, bit_rate_code 5, reserved 5.
    let bits: u32 = (u32::from(fscod) << 22)
        | (header.bitstream_id << 17)
        | (u32::from(bsmod) << 14)
        | (header.channel_mode << 11)
        | (u32::from(header.lfe) << 10)
        | (u32::from(code) << 5);
    let dac3 = boxed(b"dac3", &bits.to_be_bytes()[1..])?;
    Ok((
        audio_entry(b"ac-3", header.channels, header.sample_rate, &dac3)?,
        header.channels,
    ))
}

/// The Opus sample entry from the track's `OpusHead` (`CodecPrivate`).
///
/// # Errors
///
/// [`Error::Unsupported`] for a header that is cut or does not start with `OpusHead`.
pub(super) fn opus_entry(head: &[u8]) -> Result<Vec<u8>> {
    if head.get(..8) != Some(b"OpusHead".as_slice()) {
        return Err(Error::Unsupported("an Opus track without OpusHead"));
    }
    let parsed =
        crate::opus_head::parse(Some(head), 0).map_err(|_| Error::Unsupported("an OpusHead that is cut short"))?;
    let mut dops = vec![0u8, parsed.channels];
    dops.extend_from_slice(&parsed.pre_skip.to_be_bytes());
    dops.extend_from_slice(&parsed.input_sample_rate.to_be_bytes());
    dops.extend_from_slice(&parsed.output_gain.to_be_bytes());
    dops.push(parsed.mapping_family);
    if parsed.mapping_family != 0 {
        dops.push(parsed.stream_count);
        dops.push(parsed.coupled_count);
        dops.extend_from_slice(parsed.channel_map);
    }
    audio_entry(b"Opus", u32::from(parsed.channels), 48_000, &boxed(b"dOps", &dops)?)
}

/// Bits read MSB first; every read past the end is `None`.
struct BitReader<'a> {
    data: &'a [u8],
    at: usize,
}

impl BitReader<'_> {
    fn get(&mut self, count: usize) -> Option<u32> {
        let mut value = 0u32;
        for _ in 0..count {
            let byte = *self.data.get(self.at / 8)?;
            value = (value << 1) | u32::from((byte >> (7 - self.at % 8)) & 1);
            self.at += 1;
        }
        Some(value)
    }

    fn skip(&mut self, count: usize) -> Option<()> {
        self.at = self.at.checked_add(count)?;
        (self.at <= self.data.len() * 8).then_some(())
    }
}

/// What `eac3_parse_header` (`libavcodec/ac3_parser.c`) leaves in the header for an independent E-AC-3 frame and
/// `handle_eac3` uses.
struct Eac3Frame {
    sr_code: u32,
    bitstream_id: u32,
    bitstream_mode: u32,
    channel_mode: u32,
    lfe: bool,
    channels: u32,
    sample_rate: u32,
    /// `hdr->bit_rate / 1000`.
    data_rate: u32,
    /// `hdr->bit_rate`: what the decoder states as the stream's bit rate.
    bit_rate: u32,
    complexity_index_type_a: u32,
}

/// The first independent substream of an E-AC-3 packet that is exactly one six-block frame (no dependent substream).
fn eac3_frame(packet: &[u8]) -> Option<Eac3Frame> {
    const SAMPLE_RATES: [u32; 3] = [48_000, 44_100, 32_000];
    let mut b = BitReader { data: packet, at: 0 };
    if b.get(16)? != 0x0B77 {
        return None;
    }
    let frame_type = b.get(2)?;
    let substream = b.get(3)?;
    let frame_size = (b.get(11)? + 1) << 1;
    let sr_code = b.get(2)?;
    if frame_type != 0 || substream != 0 || sr_code == 3 || usize::try_from(frame_size).ok()? != packet.len() {
        return None;
    }
    let num_blocks = *[1u32, 2, 3, 6].get(b.get(2)? as usize)?;
    let sample_rate = *SAMPLE_RATES.get(sr_code as usize)?;
    let channel_mode = b.get(3)?;
    let lfe = b.get(1)? == 1;
    let bit_rate = u64::from(frame_size) * 8 * u64::from(sample_rate) / (u64::from(num_blocks) * 256);
    let bitstream_id = b.get(5)?;
    if num_blocks != 6 || !(11..=16).contains(&bitstream_id) {
        return None;
    }
    let mono_pairs = if channel_mode == 0 { 2 } else { 1 };
    for _ in 0..mono_pairs {
        b.skip(5)?; // dialog normalization
        if b.get(1)? == 1 {
            b.skip(8)?; // heavy dynamic range
        }
    }
    // Mixing metadata.
    if b.get(1)? == 1 {
        if channel_mode > 2 {
            b.skip(2)?; // preferred downmix
            if channel_mode & 1 == 1 {
                b.skip(6)?;
            }
            if channel_mode & 4 != 0 {
                b.skip(6)?;
            }
        }
        if lfe && b.get(1)? == 1 {
            b.skip(5)?;
        }
        for _ in 0..mono_pairs {
            if b.get(1)? == 1 {
                b.skip(6)?; // program scale factor
            }
        }
        if b.get(1)? == 1 {
            b.skip(6)?; // external program scale factor
        }
        match b.get(2)? {
            1 => b.skip(5)?,
            2 => b.skip(12)?,
            3 => {
                let size = (b.get(5)? as usize + 2) << 3;
                b.skip(size)?;
            }
            _ => {}
        }
        if channel_mode < 2 {
            for _ in 0..mono_pairs {
                if b.get(1)? == 1 {
                    b.skip(14)?; // pan information
                }
            }
        }
        if b.get(1)? == 1 {
            // Mixing configuration: six blocks, one flag each; the first block always carries its 5 bits.
            for block in 0..num_blocks {
                if block == 0 || b.get(1)? == 1 {
                    b.skip(5)?;
                }
            }
        }
    }
    // Informational metadata.
    let mut bitstream_mode = 0;
    if b.get(1)? == 1 {
        bitstream_mode = b.get(3)?;
        b.skip(2)?;
        if channel_mode == 2 {
            b.skip(4)?;
        }
        if channel_mode >= 6 {
            b.skip(2)?;
        }
        for _ in 0..mono_pairs {
            if b.get(1)? == 1 {
                b.skip(8)?;
            }
        }
        b.skip(1)?; // source sample rate code (the rate is not the reduced one)
    }
    // Six blocks: no converter synchronization flag; independent frames have no original frame size code.
    let mut complexity_index_type_a = 0;
    if b.get(1)? == 1 {
        let length = b.get(6)? as usize + 1;
        let mut i = 0;
        while i < length {
            if i == 0 {
                b.skip(7)?;
                if b.get(1)? == 1 {
                    complexity_index_type_a = b.get(8)?;
                    i += 1;
                }
            } else {
                b.skip(8)?;
            }
            i += 1;
        }
    }
    Some(Eac3Frame {
        sr_code,
        bitstream_id,
        bitstream_mode,
        channel_mode,
        lfe,
        channels: *[2u32, 1, 2, 3, 3, 4, 4, 5].get(channel_mode as usize)? + u32::from(lfe),
        sample_rate,
        data_rate: u32::try_from(bit_rate / 1000).ok()?,
        bit_rate: u32::try_from(bit_rate).ok()?,
        complexity_index_type_a,
    })
}

/// The E-AC-3 sample entry (`ec-3` with `dec3`) from the first packets the muxer gets, and its channel count.
/// `stream_first` is the track's first packet in the file when that is not `packets[0]` (after a seek): `btrt` holds the
/// bit rate of the stream as the reference's stream info read it from the start of the file, while `dec3`
/// comes from the packets it muxes.
///
/// # Errors
///
/// [`Error::Unsupported`] for anything but plain six-block frames of one independent substream.
pub(super) fn eac3_entry(packets: &[&[u8]], stream_first: Option<&[u8]>) -> Result<(Vec<u8>, u32)> {
    let unsupported = || Error::Unsupported("E-AC-3 that is not one independent substream of six-block frames");
    let first = packets.first().and_then(|p| eac3_frame(p)).ok_or_else(unsupported)?;
    let stream_bit_rate = match stream_first {
        Some(packet) => eac3_frame(packet).ok_or_else(unsupported)?.bit_rate,
        None => first.bit_rate,
    };
    let mut data_rate = 0;
    let mut complexity = 0;
    for packet in packets.iter().take(AC3_PACKETS_SEEN) {
        let frame = eac3_frame(packet).ok_or_else(unsupported)?;
        data_rate = data_rate.max(frame.data_rate);
        complexity = frame.complexity_index_type_a;
    }
    // data_rate 13, num_ind_sub 3 (0), then fscod 2, bsid 5, reserved 1, asvc 1, bsmod 3, acmod 3, lfeon 1, reserved 3,
    // num_dep_sub 4, reserved 1; the type A extension adds 7 reserved bits, a flag and the complexity index.
    let mut bits: u64 = u64::from(data_rate & 0x1FFF) << 27;
    bits |= u64::from(first.sr_code) << 22;
    bits |= u64::from(first.bitstream_id) << 17;
    bits |= u64::from(first.bitstream_mode) << 12;
    bits |= u64::from(first.channel_mode) << 9;
    bits |= u64::from(first.lfe) << 8;
    let mut payload = bits.to_be_bytes()[3..].to_vec();
    if complexity != 0 {
        payload.extend_from_slice(&[0x01, u8::try_from(complexity).map_err(|_| unsupported())?]);
    }
    let mut children = boxed(b"dec3", &payload)?;
    // The muxer's `btrt` (buffer 0, maximum and average the decoder's figure for the stream), written last.
    let mut btrt = vec![0u8; 4];
    btrt.extend_from_slice(&stream_bit_rate.to_be_bytes());
    btrt.extend_from_slice(&stream_bit_rate.to_be_bytes());
    children.extend_from_slice(&boxed(b"btrt", &btrt)?);
    Ok((
        audio_entry(b"ec-3", first.channels, first.sample_rate, &children)?,
        first.channels,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opus_head(channels: u8, family: u8, table: &[u8]) -> Vec<u8> {
        let mut head = b"OpusHead".to_vec();
        head.extend_from_slice(&[1, channels]);
        head.extend_from_slice(&312u16.to_le_bytes());
        head.extend_from_slice(&48_000u32.to_le_bytes());
        head.extend_from_slice(&0u16.to_le_bytes());
        head.push(family);
        head.extend_from_slice(table);
        head
    }

    fn flac_private(bits: u8) -> Vec<u8> {
        let mut info = vec![0u8; 34];
        // 48 kHz (0x0BB80), two channels, `bits` per sample.
        info[10..14].copy_from_slice(&[0x0B, 0xB8, 0x02 | ((bits - 1) >> 4), (bits - 1) << 4]);
        let mut private = b"fLaC".to_vec();
        private.extend_from_slice(&[0x80, 0, 0, 34]);
        private.extend_from_slice(&info);
        private
    }

    #[test]
    fn flac_entry_writes_the_bits_per_sample_of_streaminfo_as_its_sample_size() {
        for bits in [16u8, 24] {
            let entry = flac_entry(&flac_private(bits), 2, 48_000).expect("entry");
            assert_eq!(entry.get(4..8), Some(b"fLaC".as_slice()));
            assert_eq!(entry.get(26..28), Some([0, bits].as_slice()), "{bits} bit");
        }
    }

    #[test]
    fn opus_entry_writes_dops_from_the_opus_head_big_endian() {
        let entry = opus_entry(&opus_head(2, 0, &[])).expect("entry");
        let dops = entry.windows(4).position(|w| w == b"dOps").expect("dOps") - 4;
        assert_eq!(
            entry.get(dops..).expect("tail"),
            [
                0, 0, 0, 19, b'd', b'O', b'p', b's', 0, 2, 0x01, 0x38, 0, 0, 0xBB, 0x80, 0, 0, 0
            ]
            .as_slice()
        );
        assert_eq!(entry.get(4..8), Some(b"Opus".as_slice()));
    }

    #[test]
    fn opus_entry_copies_the_channel_mapping_table_and_refuses_cut_or_foreign_headers() {
        let table = [4, 2, 0, 4, 1, 2, 3, 5];
        let entry = opus_entry(&opus_head(6, 1, &table)).expect("entry");
        assert!(entry.windows(8).any(|w| w == table));
        assert!(opus_entry(&opus_head(6, 1, &table[..3])).is_err(), "table cut short");
        assert!(opus_entry(b"OpusTags").is_err());
        assert!(opus_entry(&[]).is_err());
    }

    /// A 44.1 kHz stereo E-AC-3 frame of six blocks, `bytes` long (even), with every optional field off.
    fn eac3_frame_of(bytes: usize) -> Vec<u8> {
        let words = u16::try_from(bytes / 2 - 1).expect("a small frame");
        let mut frame = vec![0u8; bytes];
        let [high, low] = words.to_be_bytes();
        // sync, frame type 0 and substream 0, the frame size in words minus one, then fscod 1 (44.1 kHz), numblkscod 3,
        // acmod 2 and no LFE, then bsid 16.
        frame[..6].copy_from_slice(&[0x0B, 0x77, high & 0x07, low, 0x74, 0x80]);
        frame
    }

    /// After a seek `btrt` holds the bit rate of the track's first frame in the file (what the reference's
    /// stream info read), not that of the first frame muxed; ffmpeg's encoder alternates 416 and 418 bytes at 44.1 kHz.
    #[test]
    fn eac3_entry_takes_btrt_from_the_streams_first_frame_after_a_seek() {
        let (first, later) = (eac3_frame_of(416), eac3_frame_of(418));
        let btrt = |entry: &[u8]| {
            entry
                .get(entry.len() - 8..)
                .map(<[u8]>::to_vec)
                .expect("btrt at the end")
        };
        let rate = |value: u32| [value.to_be_bytes(), value.to_be_bytes()].concat();
        let (unseeked, _) = eac3_entry(&[&first, &later], None).expect("a valid frame");
        assert_eq!(btrt(&unseeked), rate(95_550));
        let (seeked, _) = eac3_entry(&[&later, &later], Some(&first)).expect("a valid frame");
        assert_eq!(btrt(&seeked), rate(95_550));
        let (from_muxed, _) = eac3_entry(&[&later, &later], None).expect("a valid frame");
        assert_eq!(btrt(&from_muxed), rate(96_009));
        assert!(eac3_entry(&[&later], Some(&[0x0B, 0x77])).is_err());
    }

    #[test]
    fn ac3_and_eac3_entries_refuse_empty_and_garbage_packets_without_panicking() {
        assert!(ac3_entry(&[]).is_err());
        assert!(eac3_entry(&[], None).is_err());
        for seed in 0..64u8 {
            let packet: Vec<u8> = (0..200u32)
                .map(|i| (i as u8).wrapping_mul(seed).wrapping_add(seed))
                .collect();
            assert!(ac3_entry(&[&packet]).is_err());
            assert!(eac3_entry(&[&packet], None).is_err());
            let mut sync = vec![0x0B, 0x77];
            sync.extend_from_slice(&packet);
            let _ = (ac3_entry(&[&sync]), eac3_entry(&[&sync], None)); // either answer, never a panic
        }
    }
}
