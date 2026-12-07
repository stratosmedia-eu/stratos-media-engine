// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2007 Justin Ruggles
// Copyright (c) 2009 Peter Ross
// Copyright (c) Stratos Contributors. Modified: ported to Rust as the CAF probe, 2026-10-30.
// Derived from: ffmpeg/libavformat/cafdec.c @ 1041abdc962f

//! The CAF probe: what `read_header` of `cafdec.c` makes of a Core Audio Format file with PCM or ALAC.
//!
//! **Served:** a `desc` chunk of linear PCM (8 to 32-bit integer, 32 and 64-bit float, either byte order), A-law, mu-law or
//! ALAC; a `chan` chunk that names the layout; for ALAC a `kuki` cookie that agrees with the description and a `pakt` table
//! (before or after the data); an `info` chunk (the tags); chunks FFmpeg skips. PCM has constant packets, so its frame count is the
//! data size over the packet size; ALAC counts the frames of its packet table. **Falls back** ([`Error::Unsupported`] with the
//! reason): every other codec (AAC, Opus, MP3, ...), a file without `chan`, `chan` with channel descriptions or a count
//! different from the description's, a data chunk of unknown or oversized length, one that is not a whole number of packets or
//! with bytes after it (PCM),
//! an ALAC cookie that disagrees with the description or a packet table that is missing or cut, an `info` chunk with a key over
//! 31 bytes, a value over 1023 bytes or text that is not UTF-8.

use crate::alac_config;
use crate::caf_header;
use crate::codec::CodecId;
use crate::malformed::{Error, Result};
use crate::mp4::chan::parse_chan_box;
use crate::mp4::lpcm;
use crate::probe::{
    AnalysisNeeded, Container, Disposition, FormatInfo, ProbeResult, Rational, StreamExtra, StreamInfo, StreamKind,
    TimeValue,
};
use crate::source::ByteSource;
use crate::tag_list::TagList;

/// Most chunks walked.
const MAX_CHUNKS: usize = 4096;
/// Largest `chan`, `kuki` and `info` chunk read.
const MAX_SMALL_CHUNK: u64 = 1 << 20;
/// Most packets read from a packet table.
const MAX_PACKETS: u64 = 1 << 20;
/// `desc` chunk position: 8 header bytes, then the chunk header.
const DESC_AT: u64 = 8;
/// ALAC cookie pieces (`read_kuki_chunk`).
const ALAC_PREAMBLE: usize = 12;
const ALAC_HEADER: usize = 36;
const ALAC_NEW_KUKI: usize = 24;
/// `ALAC_LAYOUTS` of the decoder by channel count (as in the MP4 probe).
const ALAC_LAYOUTS: [&str; 8] = ["mono", "stereo", "3.0", "4.0", "5.0", "5.1", "6.1(back)", "7.1(wide)"];

fn unsupported<T>(reason: &'static str) -> Result<T> {
    Err(Error::Unsupported(reason))
}

fn be32(bytes: &[u8], at: usize) -> Option<u32> {
    bytes
        .get(at..at + 4)
        .and_then(|b| <[u8; 4]>::try_from(b).ok())
        .map(u32::from_be_bytes)
}

fn be64(bytes: &[u8], at: usize) -> Option<u64> {
    bytes
        .get(at..at + 8)
        .and_then(|b| <[u8; 8]>::try_from(b).ok())
        .map(u64::from_be_bytes)
}

/// `ff_mp4_read_descr_len`: seven bits per byte, the high bit saying more follow, at most four bytes.
fn descr_len(bytes: &[u8], at: &mut usize) -> Option<u64> {
    let mut len = 0u64;
    for _ in 0..4 {
        let byte = *bytes.get(*at)?;
        *at += 1;
        len = (len << 7) | u64::from(byte & 0x7f);
        if byte & 0x80 == 0 {
            return Some(len);
        }
    }
    Some(len)
}

/// The codec, `sample_fmt` and bits per sample of a linear PCM description.
fn pcm_codec(bits: u32, flags: u32) -> Option<(CodecId, &'static str, u32)> {
    Some(match lpcm::codec(bits, (flags ^ 0x2) | 0x4)? {
        lpcm::Codec::PcmU8 => (CodecId::PcmU8, "u8", 8),
        lpcm::Codec::PcmS8 => (CodecId::PcmS8, "u8", 8),
        lpcm::Codec::PcmS16le => (CodecId::PcmS16le, "s16", 16),
        lpcm::Codec::PcmS16be => (CodecId::PcmS16be, "s16", 16),
        lpcm::Codec::PcmS24le => (CodecId::PcmS24le, "s32", 24),
        lpcm::Codec::PcmS24be => (CodecId::PcmS24be, "s32", 24),
        lpcm::Codec::PcmS32le => (CodecId::PcmS32le, "s32", 32),
        lpcm::Codec::PcmS32be => (CodecId::PcmS32be, "s32", 32),
        lpcm::Codec::PcmF32le => (CodecId::PcmF32le, "flt", 32),
        lpcm::Codec::PcmF32be => (CodecId::PcmF32be, "flt", 32),
        lpcm::Codec::PcmF64le => (CodecId::PcmF64le, "dbl", 64),
        lpcm::Codec::PcmF64be => (CodecId::PcmF64be, "dbl", 64),
        _ => return None,
    })
}

/// The `pakt` chunk: counts, priming and remainder, and the frames of the packets for variable ones.
struct PacketTable {
    valid_frames: u64,
    priming: u32,
    remainder: u32,
    /// Sum of the packets' frames (variable packets) or `frames_per_packet * num_packets`.
    packet_frames: u64,
    num_packets: u64,
}

/// Probes a CAF file.
///
/// # Errors
///
/// [`Error::Unsupported`] for every shape described in the module documentation; [`Error::Io`] for a failing source.
pub fn probe(source: &mut dyn ByteSource) -> Result<ProbeResult> {
    let len = source.len();
    let mut head = [0u8; 52];
    if len < 52 {
        return unsupported("a file too short for the CAF probe");
    }
    source.read_exact_at(0, &mut head)?;
    if !caf_header::probe(&head) {
        return unsupported("not a CAF file FFmpeg detects");
    }
    let desc = head.get(DESC_AT as usize + 12..).unwrap_or_default();
    let rate_f = f64::from_bits(be64(desc, 0).unwrap_or(0));
    // `av_clipd(.., 0, INT_MAX)` stored in an int: the value truncated toward zero.
    let rate_clipped = if rate_f.is_nan() {
        0.0
    } else {
        rate_f.clamp(0.0, f64::from(i32::MAX))
    };
    let sample_rate = rate_clipped as u32;
    let tag: [u8; 4] = desc
        .get(8..12)
        .and_then(|b| <[u8; 4]>::try_from(b).ok())
        .unwrap_or_default();
    let flags = be32(desc, 12).unwrap_or(0);
    let bytes_per_packet = be32(desc, 16).unwrap_or(0);
    let frames_per_packet = be32(desc, 20).unwrap_or(0);
    let channels = be32(desc, 24).unwrap_or(0);
    let bits = be32(desc, 28).unwrap_or(0);
    if [bytes_per_packet, frames_per_packet, channels]
        .iter()
        .any(|&v| v > i32::MAX as u32)
    {
        return unsupported("a description with a negative field");
    }
    if sample_rate == 0 || channels == 0 {
        return unsupported("a description without a rate or channels");
    }
    // The bit rate of constant packets (`read_desc_chunk`).
    let constant = frames_per_packet > 0 && bytes_per_packet > 0;
    let desc_bit_rate = if constant {
        u64::from(sample_rate) * u64::from(bytes_per_packet) * 8 / u64::from(frames_per_packet)
    } else {
        0
    };
    enum Kind {
        Pcm(CodecId, &'static str, u32),
        Alac,
    }
    let kind = match &tag {
        b"lpcm" => match pcm_codec(bits, flags) {
            Some((codec, fmt, codec_bits)) if codec_bits == bits => Kind::Pcm(codec, fmt, codec_bits),
            _ => return unsupported("a linear PCM depth or flags this reader does not model"),
        },
        b"alaw" => Kind::Pcm(CodecId::PcmAlaw, "s16", 8),
        b"ulaw" => Kind::Pcm(CodecId::PcmMulaw, "s16", 8),
        b"alac" => Kind::Alac,
        _ => return unsupported("a CAF codec other than PCM, A-law, mu-law and ALAC"),
    };
    if matches!(kind, Kind::Pcm(..)) && !(constant && frames_per_packet == 1) {
        return unsupported("PCM with variable or multi-frame packets");
    }

    let mut position = DESC_AT + 12 + 32;
    let mut data: Option<(u64, i64)> = None;
    let mut chan: Option<Vec<u8>> = None;
    let mut cookie: Option<Vec<u8>> = None;
    let mut table: Option<PacketTable> = None;
    let mut tags = TagList::default();
    for _ in 0..MAX_CHUNKS {
        if position.saturating_add(12) > len {
            break;
        }
        let mut chunk = [0u8; 12];
        source.read_exact_at(position, &mut chunk)?;
        let chunk_tag: [u8; 4] = [chunk[0], chunk[1], chunk[2], chunk[3]];
        let size = i64::from_be_bytes([
            chunk[4], chunk[5], chunk[6], chunk[7], chunk[8], chunk[9], chunk[10], chunk[11],
        ]);
        let body = position + 12;
        if size < 0 {
            return unsupported("a chunk of unknown size");
        }
        let size = size as u64;
        if body.saturating_add(size) > len && &chunk_tag != b"data" {
            return unsupported("a chunk that runs past the end of the file");
        }
        match &chunk_tag {
            b"data" => {
                if data.is_some() {
                    return unsupported("a second data chunk");
                }
                if size < 4 {
                    return unsupported("a data chunk without an edit count");
                }
                data = Some((body + 4, (size - 4) as i64));
            }
            b"chan" => {
                if chan.is_some() || size > MAX_SMALL_CHUNK {
                    return unsupported("a second or too big chan chunk");
                }
                let mut bytes = vec![0u8; size as usize];
                source.read_exact_at(body, &mut bytes)?;
                chan = Some(bytes);
            }
            b"kuki" => {
                if !matches!(kind, Kind::Alac) || cookie.is_some() || size > MAX_SMALL_CHUNK {
                    return unsupported("a magic cookie this reader does not model");
                }
                let mut bytes = vec![0u8; size as usize];
                source.read_exact_at(body, &mut bytes)?;
                // Old style: `frma`, `alac` and the 36-byte atom; new style: the last 24 bytes of it.
                let atom =
                    if bytes.len() >= ALAC_PREAMBLE + ALAC_HEADER && bytes.get(4..12) == Some(b"frmaalac".as_slice()) {
                        bytes
                            .get(ALAC_PREAMBLE..ALAC_PREAMBLE + ALAC_HEADER)
                            .map(<[u8]>::to_vec)
                    } else if bytes.len() >= ALAC_NEW_KUKI && bytes.get(4..12) != Some(b"frmaalac".as_slice()) {
                        let mut atom = Vec::with_capacity(ALAC_HEADER);
                        atom.extend(36u32.to_be_bytes());
                        atom.extend(b"alac");
                        atom.extend(0u32.to_be_bytes());
                        atom.extend(bytes.get(..ALAC_NEW_KUKI).unwrap_or_default());
                        Some(atom)
                    } else {
                        None
                    };
                cookie = atom;
                if cookie.is_none() {
                    return unsupported("an ALAC magic cookie that is too short");
                }
            }
            b"pakt" => {
                if table.is_some() || size > MAX_SMALL_CHUNK * 16 {
                    return unsupported("a second or too big packet table");
                }
                let mut bytes = vec![0u8; size as usize];
                source.read_exact_at(body, &mut bytes)?;
                let (Some(num_packets), Some(valid), Some(priming), Some(remainder)) =
                    (be64(&bytes, 0), be64(&bytes, 8), be32(&bytes, 16), be32(&bytes, 20))
                else {
                    return unsupported("a cut packet table");
                };
                if num_packets > MAX_PACKETS || valid > u64::from(u32::MAX) * 2 {
                    return unsupported("a packet table of an unusual size");
                }
                let mut at = 24usize;
                let mut packet_frames = 0u64;
                if constant {
                    packet_frames = u64::from(frames_per_packet) * num_packets;
                } else {
                    for _ in 0..num_packets {
                        let bytes_in = if bytes_per_packet != 0 {
                            u64::from(bytes_per_packet)
                        } else {
                            descr_len(&bytes, &mut at).unwrap_or(u64::MAX)
                        };
                        let frames = if frames_per_packet != 0 {
                            u64::from(frames_per_packet)
                        } else {
                            descr_len(&bytes, &mut at).unwrap_or(u64::MAX)
                        };
                        if bytes_in == u64::MAX || frames == u64::MAX || at > bytes.len() {
                            return unsupported("a packet table that is cut");
                        }
                        packet_frames += frames;
                    }
                }
                table = Some(PacketTable {
                    valid_frames: valid,
                    priming,
                    remainder,
                    packet_frames,
                    num_packets,
                });
            }
            b"info" => {
                if size > MAX_SMALL_CHUNK {
                    return unsupported("an info chunk that is too big");
                }
                let mut bytes = vec![0u8; size as usize];
                source.read_exact_at(body, &mut bytes)?;
                let Some(entries) = be32(&bytes, 0) else {
                    return unsupported("a cut info chunk");
                };
                // `3 * nb_entries > size`: the chunk is ignored.
                if u64::from(entries) * 3 <= size {
                    let mut at = 4usize;
                    for _ in 0..entries {
                        if at >= bytes.len() {
                            break;
                        }
                        let mut strings = [String::new(), String::new()];
                        for (index, text) in strings.iter_mut().enumerate() {
                            let rest = bytes.get(at..).unwrap_or_default();
                            let end = rest.iter().position(|&b| b == 0);
                            let Some(end) = end else {
                                return unsupported("an info string without its terminator");
                            };
                            let limit = if index == 0 { 31 } else { 1023 };
                            if end > limit {
                                return unsupported("an info key over 31 bytes or a value over 1023");
                            }
                            let Ok(string) = std::str::from_utf8(rest.get(..end).unwrap_or_default()) else {
                                return unsupported("info text that is not UTF-8");
                            };
                            *text = string.to_owned();
                            at += end + 1;
                        }
                        let [key, value] = strings;
                        if !key.is_empty() {
                            tags.set(&key, value);
                        }
                    }
                }
            }
            _ => {}
        }
        position = body.saturating_add(size);
    }
    let Some((data_start, data_size)) = data else {
        return unsupported("no data chunk");
    };
    let Some(chan_bytes) = chan else {
        return unsupported("no chan chunk");
    };
    if data_size < 0 || data_start.saturating_add(data_size as u64) > len {
        return unsupported("a data chunk that runs past the end of the file");
    }
    let data_size = data_size as u64;

    let mut payload = vec![0u8; 4];
    payload.extend_from_slice(&chan_bytes);
    let layout = match parse_chan_box(&payload, None) {
        Ok(layout) if u32::from(layout.channels) == channels => layout.ffprobe_name(),
        _ => return unsupported("a chan chunk this reader does not model or that disagrees with the description"),
    };
    let Some(mut channel_layout) = layout else {
        return unsupported("a chan layout that names none");
    };

    let (codec, sample_fmt, codec_bits, raw_bits, extradata_size, frames, nb_frames, priming, stream_bit_rate);
    match kind {
        Kind::Pcm(c, fmt, b) => {
            if data_size % u64::from(bytes_per_packet) != 0 {
                return unsupported("a data chunk that is not a whole number of packets");
            }
            // The packets run on to the end of the file (ffprobe counts bytes after the data chunk as samples).
            if data_start + data_size != len {
                return unsupported("bytes after the PCM data chunk");
            }
            if table.is_some() {
                return unsupported("a packet table beside constant PCM packets");
            }
            let is_wide = matches!(
                c,
                CodecId::PcmS24le | CodecId::PcmS24be | CodecId::PcmS32le | CodecId::PcmS32be
            );
            codec = c;
            sample_fmt = fmt;
            codec_bits = b;
            raw_bits = is_wide.then_some(b);
            extradata_size = 0;
            frames = data_size / u64::from(bytes_per_packet) * u64::from(frames_per_packet);
            nb_frames = frames;
            priming = 0;
            stream_bit_rate = (desc_bit_rate > 0).then_some(desc_bit_rate);
        }
        Kind::Alac => {
            if bytes_per_packet != 0 {
                return unsupported("ALAC with constant packet bytes");
            }
            let Some(atom) = &cookie else {
                return unsupported("no ALAC magic cookie");
            };
            let Ok(config) = alac_config::parse(atom) else {
                return unsupported("an ALAC cookie this reader does not model");
            };
            if config.sample_rate != sample_rate
                || u32::from(config.channels) != channels
                || !(1..=8).contains(&channels)
            {
                return unsupported("an ALAC cookie that disagrees with the description");
            }
            let Some(table) = &table else {
                return unsupported("ALAC without a packet table");
            };
            let fmt = match config.bit_depth {
                16 => "s16p",
                24 => "s32p",
                _ => return unsupported("an ALAC depth this reader does not model"),
            };
            // The decoder names the layout of its channel count, whatever the `chan` chunk said.
            let Some(decoder_layout) = ALAC_LAYOUTS.get(usize::try_from(channels).unwrap_or(0).wrapping_sub(1)) else {
                return unsupported("an ALAC channel count with no decoder layout");
            };
            channel_layout = decoder_layout;
            if !constant && table.num_packets == 0 {
                return unsupported("an empty packet table");
            }
            let total = i128::from(table.packet_frames) - i128::from(table.priming) - i128::from(table.remainder);
            if total <= 0 {
                return unsupported("a packet table of no length");
            }
            codec = CodecId::Alac;
            sample_fmt = fmt;
            codec_bits = 0;
            raw_bits = Some(u32::from(config.bit_depth));
            extradata_size = ALAC_HEADER;
            frames = total as u64;
            nb_frames = table.valid_frames + u64::from(table.priming) + u64::from(table.remainder);
            priming = table.priming;
            // Variable packets: `sample_rate * 8 * (data_size / duration)`.
            stream_bit_rate = if constant {
                None
            } else {
                let rate = u64::from(sample_rate) * 8 * (data_size / frames);
                (rate > 0).then_some(rate)
            };
        }
    }
    if frames == 0 {
        return unsupported("no frames");
    }
    let Some(duration_us) = TimeValue::new(frames, sample_rate).in_units(1_000_000) else {
        return unsupported("a duration that does not fit");
    };
    if duration_us == 0 {
        return unsupported("a duration under a microsecond");
    }
    // `ic->bit_rate`: the file's bits over its duration, as a double truncated to an integer.
    let format_bit_rate = (len as f64 * 8.0 * 1_000_000.0 / duration_us as f64) as u64;
    let time_base = Rational {
        num: 1,
        den: u64::from(sample_rate),
    };
    let long_name = crate::codec_long_name::long_name(&codec).unwrap_or_default();
    let stream = StreamInfo {
        index: 0,
        kind: StreamKind::Audio,
        codec,
        profile: None,
        width: None,
        height: None,
        pix_fmt: None,
        sample_rate: Some(sample_rate),
        channels: Some(channels),
        channel_layout: Some(channel_layout),
        level: None,
        bits_per_raw_sample: raw_bits,
        nal_length_size: None,
        codec_tag: u32::from_le_bytes(tag),
        r_frame_rate: Some(Rational { num: 0, den: 0 }),
        avg_frame_rate: Some(Rational { num: 0, den: 0 }),
        time_base,
        duration: Some(TimeValue {
            ticks: frames,
            time_base,
        }),
        language: None,
        disposition: Disposition::default(),
        bit_rate: stream_bit_rate,
        nb_frames: Some(nb_frames),
        tags: Vec::new(),
        tags_complete: true,
        side_data: Vec::new(),
        side_data_absent: true,
        ffprobe_extra: Some(StreamExtra {
            codec_long_name: long_name,
            mime_codec_string: String::new(),
            coded_size: None,
            has_b_frames: None,
            chroma_location: None,
            sample_fmt: Some(sample_fmt),
            bits_per_sample: codec_bits,
            initial_padding: priming,
            id: None,
            start_pts: 0,
            duration_ts: Some(frames),
            extradata_size,
            audio_service_type: None,
        }),
        sample_aspect_ratio: None,
        display_aspect_ratio: None,
        field_order: None,
        color_range: None,
        color_space: None,
        color_transfer: None,
        color_primaries: None,
        video_signal_known: true,
        codec_private: Vec::new(),
    };
    Ok(ProbeResult {
        format: FormatInfo {
            container: Container::Caf,
            duration: Some(TimeValue::new(duration_us, 1_000_000)),
            bit_rate: Some(format_bit_rate),
            probe_score: Some(100),
            start_time: Some(TimeValue::new(0, 1_000_000)),
            tags: tags.entries,
            tags_complete: tags.complete,
            attachments_complete: true,
        },
        streams: vec![stream],
        chapters: Vec::new(),
        chapters_complete: true,
        analysis_needed: Some(AnalysisNeeded {
            bytes: data_start.saturating_add(u64::from(bytes_per_packet.max(4096)) * 8),
            micros: 0,
        }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::SliceSource;

    const PCM: &[u8] = include_bytes!("../tests/fixtures/caf/caf_pcm_s16be_st_44k.caf");
    const ALAC: &[u8] = include_bytes!("../tests/fixtures/caf/caf_alac_st_48k.caf");
    const AAC: &[u8] = include_bytes!("../tests/fixtures/caf/aac_44100.caf");

    fn probed(bytes: &[u8]) -> ProbeResult {
        probe(&mut SliceSource::new(bytes)).expect("a served file")
    }

    #[test]
    fn pcm_gives_the_frames_of_the_data_and_the_constant_packet_bit_rate() {
        let result = probed(PCM);
        assert_eq!(
            (result.format.container, result.format.probe_score),
            (Container::Caf, Some(100))
        );
        let stream = result.streams.first().expect("one stream");
        assert_eq!(stream.codec, CodecId::PcmS16be);
        assert_eq!(stream.codec_tag_string(), "lpcm");
        assert_eq!(
            (stream.sample_rate, stream.channels, stream.channel_layout),
            (Some(44_100), Some(2), Some("stereo"))
        );
        assert_eq!(stream.bit_rate, Some(1_411_200));
    }

    #[test]
    fn alac_gives_the_packet_table_frames_priming_and_the_cookie_depth() {
        let result = probed(ALAC);
        let stream = result.streams.first().expect("one stream");
        assert_eq!(stream.codec, CodecId::Alac);
        assert_eq!(stream.bits_per_raw_sample, Some(16));
        assert_eq!(stream.ffprobe_extra.as_ref().map(|e| e.extradata_size), Some(36));
    }

    #[test]
    fn other_codecs_and_cut_files_are_unsupported() {
        assert!(matches!(
            probe(&mut SliceSource::new(AAC)),
            Err(Error::Unsupported(text)) if text.contains("other than PCM")
        ));
        assert!(probe(&mut SliceSource::new(&PCM[..PCM.len() - 100])).is_err());
        assert!(probe(&mut SliceSource::new(b"caff")).is_err());
    }

    #[test]
    fn every_prefix_of_a_served_file_is_handled_without_a_panic() {
        for bytes in [PCM, ALAC] {
            for cut in 0..bytes.len().min(400) {
                let _ = probe(&mut SliceSource::new(bytes.get(..cut).unwrap_or_default()));
            }
        }
    }

    proptest::proptest! {
        #[test]
        fn random_chunks_after_the_description_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..400)) {
            let mut data = PCM[..52].to_vec();
            data.extend(bytes);
            let _ = probe(&mut SliceSource::new(&data));
        }
    }
}
