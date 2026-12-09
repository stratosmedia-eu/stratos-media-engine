// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.
// Copyright (c) 2000, 2001, 2002 Fabrice Bellard (FFmpeg mux.c).
// Copyright (c) 2003 Thomas Raivio
// Copyright (c) 2004 Gildas Bazin <gbazin at videolan dot org>
// Copyright (c) 2009 Baptiste Coudurier <baptiste dot coudurier at gmail dot com>
// Copyright (c) 2008 Vitor Sessak
// Copyright (c) 2007 Ian Caulfield (FFmpeg MLP parser).
// Copyright (c) 2007 Bobby Bingham
// Derived from: jellyfin-ffmpeg/libavformat/mux.c @ 7250de8375a4
// Derived from: jellyfin-ffmpeg/libavcodec/decode.c @ 7250de8375a4
// Derived from: jellyfin-ffmpeg/libavfilter/avfiltergraph.c @ 7250de8375a4
// Derived from: jellyfin-ffmpeg/libavformat/movenc.c @ 7250de8375a4
// Derived from: jellyfin-ffmpeg/fftools/ffmpeg_demux.c @ 7250de8375a4
// Derived from: jellyfin-ffmpeg/libavcodec/mlp_parser.c @ 7250de8375a4
// Modified: Order encoded audio and video, handle AAC priming and TrueHD restarts, and check AC-3 init.

//! Audio re-encoded inside an HLS remux: Jellyfin's `-codec:a:0 ac3|eac3 -ac <n> -ab <b>` with the video
//! copied. The packets of the mapped AC-3 or E-AC-3 audio stream are decoded (float decoder, like FFmpeg's `ac3`/`eac3`
//! decoders), cut into 1536-sample frames and encoded by the float AC-3 family encoder; every other packet passes through.
//! **DTS** is a third source: the core decoder of [`sme_audio::dca`] gives the same float planes; FFmpeg's DTS
//! decoder attaches no downmix metadata, so a 5.1 to stereo mix uses libswresample's default levels (centre and
//! surround at 1/sqrt 2).
//!
//! What FFmpeg does that this reproduces: the first packet's `skip_samples` (an MP4 edit list that starts inside the
//! first frame, AC-3's 256) drops that many decoded samples and moves the first presentation time forward by as many;
//! the encoder's `initial_padding` (256) moves every output time back; the encoder frames the samples regardless of
//! the source's frame size, the last one short; and the muxer interleaves the two streams by decode time.
//!
//! Two shapes of channel layout are served: the identity (the source's layout is the default layout of the requested
//! channel count) and 5.1 to stereo (the `-ac 2` Jellyfin and Stratos send for a 5.1 source), which FFmpeg
//! does in libswresample's rematrix with the mix levels of the frame's downmix metadata ([`Mix6to2`]).
//! When the rates differ, the scalar libswresample filter runs before the rematrix.
//! Jellyfin's boost `-af volume=<n>` multiplies every decoded sample by the single-precision gain before the
//! mix, as `af_volume.c` does for float samples. **Matroska input** differs from MP4 only in how the decoder
//! sees the times, [`SourceTiming::Ticks`]. A stream that does not continue exactly where the last packet ended is an
//! error (the run then hands over to the fallback).
//!
//! **AAC** is the second output: Jellyfin's `-codec:a:0 aac -ac <n> -ab <b>` with the same decoder, mix and
//! gain, the native AAC encoder ([`sme_audio::aac_enc`]) on 1024-sample frames. It delays its output by one frame and
//! dates every packet 1024 samples before its frame (`audio_frame_queue.c`); a six-channel request is encoded as 5.1
//! with back channels, the first six-channel layout the encoder lists (FFmpeg's format negotiation, measured: the
//! AudioSpecificConfig says channel configuration 6), which takes the side channels as they are.
//!
//! The encoded bytes are not in the input file: the packets point into a virtual range above [`VIRTUAL_BASE`] that
//! [`OverlaySource`] serves from a bounded window of the newest frames.

mod truehd;
pub use truehd::validate_truehd_source;

use crate::malformed::{Error, Malformed, Result};
use crate::probe::{Container, Rational, StreamInfo};
use crate::remux::mkv_audio::{aac_entry, ac3_entry, eac3_entry};
use crate::remux::mkv_remux::rescale_delta;
use crate::remux::segmenter::{Decision, PacketInfo, Segmenter};
use crate::remux::session::{ByteRange, Packet, PacketSource};
use crate::source::ByteSource;
use sme_audio::aac_dec::{AacDecoder, MAX_FRAME_BYTES as MAX_AAC_PACKET_BYTES};
use sme_audio::aac_enc::{AacEncoder, AacPacket, SAMPLE_RATES};
use sme_audio::ac3::decoder::{Ac3Decoder, DecoderOptions, DownmixInfo, Pcm};
use sme_audio::ac3::encoder::{Ac3Encoder, Codec, EncoderOptions, Precision, Samples};
use sme_audio::dca::DcaDecoder;
use sme_audio::flac::{self, StreamFormat as FlacFormat};
use sme_audio::mp3;
pub use sme_audio::rematrix::{LAYOUT_5POINT1, LAYOUT_5POINT1_BACK, LAYOUT_STEREO, Mix6to2, default_layout};
use sme_audio::resample::FloatResampler;
pub use sme_audio::volume::Gain;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

/// The first offset of the virtual range the encoded frames live at: far above any file the engine reads.
pub const VIRTUAL_BASE: u64 = 1 << 56;

/// How many bytes of the newest encoded frames stay readable. A segment of audio is a few hundred kilobytes at the
/// highest AC-3 rate (640 kb/s); the window is far larger than any segment a run holds, and bounds the memory of a
/// long film.
const WINDOW_BYTES: usize = 64 << 20;

/// Most a decoded frame's time may differ from the end of the one before (in samples), below one AC-3 frame: a larger jump
/// is not served.
const MAX_JUMP: i64 = 768;

/// Samples per AC-3 frame.
const FRAME_SAMPLES: usize = 1536;

/// Samples per AAC frame.
const AAC_FRAME_SAMPLES: usize = 1024;

/// The AAC encoder's delay (`initial_padding`).
const AAC_DELAY: i64 = 1024;

/// Most samples the FIFO may hold before a frame is cut: a source frame is at most 1536 samples per channel.
const MAX_FIFO_SAMPLES: usize = 4 * FRAME_SAMPLES;

/// Most packets the queue may hold while it waits for the audio to start (a late `-ss`): a packet is a few dozen bytes, and
/// a film has well under this many video packets before any audio the seek keeps.
const MAX_QUEUED_PACKETS: usize = 1 << 22;

/// The encoder the command asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputCodec {
    /// `-codec:a:0 ac3`.
    Ac3,
    /// `-codec:a:0 eac3`.
    Eac3,
    /// `-codec:a:0 aac`.
    Aac,
}

impl OutputCodec {
    /// The output sample rates that the FFmpeg CLI advertises for this encoder.
    pub fn rates(self) -> &'static [u32] {
        match self {
            Self::Ac3 | Self::Eac3 => &[48_000, 44_100, 32_000],
            Self::Aac => &SAMPLE_RATES,
        }
    }
}

/// The accurate-seek trim in the mapped audio clock (`ffmpeg_demux.c`). Retained input times include their origin.
///
/// # Errors
///
/// A seek plus its input origin that does not fit the microsecond clock.
pub fn trim_start_us(seek: Option<i64>, copy_timestamps: bool, origin_us: i64) -> Result<Option<i64>> {
    seek.map(|us| {
        if copy_timestamps {
            us.checked_add(origin_us)
                .ok_or(Error::Unsupported("an audio seek beyond the input timeline"))
        } else {
            Ok(0)
        }
    })
    .transpose()
}

/// The codec of the audio that is decoded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceCodec {
    /// AC-3 or E-AC-3.
    Ac3,
    /// DTS core.
    Dts,
    /// A complete MPEG Layer III frame.
    Mp3,
    /// One TrueHD access unit at 48 kHz in Matroska.
    TrueHd,
    /// A FLAC packet containing one frame with stable STREAMINFO fields.
    Flac(FlacFormat),
    /// A raw AAC-LC block from MP4/MOV or Matroska (AUD-02b).
    Aac {
        /// The sample clock of the AAC blocks.
        sample_rate: u32,
        /// MPEG-4 default channel configuration (1, 2 or 6).
        channel_config: u8,
    },
}

impl SourceCodec {
    /// Resolve the STREAMINFO for an existing FLAC packet path.
    pub fn from_flac(stream: &StreamInfo, container: Container) -> Option<Self> {
        let private = &stream.codec_private;
        let info = match container {
            Container::Flac | Container::Mp4 => crate::flac_streaminfo::parse(private).ok()?,
            Container::Matroska => crate::flac_metadata::parse(private).ok()??.streaminfo,
            _ => return None,
        };
        let layout = match info.channels {
            1 => "mono",
            2 => "stereo",
            6 => "5.1",
            _ => return None,
        };
        if !matches!(info.bits_per_sample, 16 | 24)
            || stream.channel_layout != Some(layout)
            || stream.sample_rate != Some(info.sample_rate)
            || stream.channels != Some(u32::from(info.channels))
        {
            return None;
        }
        Some(Self::Flac(FlacFormat {
            sample_rate: info.sample_rate,
            channels: info.channels,
            bits_per_sample: info.bits_per_sample,
            max_block_size: info.max_block_size,
        }))
    }

    /// Plain 1024-sample AAC-LC with explicitly disabled SBR and a supported declared channel layout.
    pub fn from_aac(stream: &StreamInfo, container: Container) -> Option<Self> {
        if !matches!(container, Container::Mp4 | Container::Matroska) {
            return None;
        }
        let asc = crate::mpeg4audio::parse(&stream.codec_private).ok()?;
        if asc.signalled_object_type != 2
            || asc.frame_length_short != Some(false)
            || asc.sbr != Some(false)
            || asc.ps == Some(true)
            || !matches!(asc.channel_configuration, 1 | 2 | 6)
            || stream.sample_rate != Some(asc.sample_rate)
            || stream.channels != Some(asc.channels)
        {
            return None;
        }
        Some(Self::Aac {
            sample_rate: asc.sample_rate,
            channel_config: u8::try_from(asc.channel_configuration).ok()?,
        })
    }
}

// libswresample's default matrix levels for decoders that attach no downmix side data.
const DEFAULT_DOWNMIX: DownmixInfo = DownmixInfo {
    preferred_downmix: 0,
    center_mix_level: std::f32::consts::FRAC_1_SQRT_2,
    surround_mix_level: std::f32::consts::FRAC_1_SQRT_2,
    lfe_mix_level_exists: false,
};

/// The decoder of the source audio.
pub(super) enum Decoder {
    Ac3(Box<Ac3Decoder>),
    Dts(Box<DcaDecoder>),
    Mp3(Box<mp3::Decoder>),
    TrueHd(Box<truehd::Decoder>),
    Flac(FlacFormat),
    Aac { decoder: Box<AacDecoder>, sample_rate: u32 },
}

/// One decoded source frame, whichever the codec.
pub(super) struct SourceFrame {
    pub(super) planes: Vec<Vec<f32>>,
    pub(super) channel_layout: u64,
    pub(super) sample_rate: u32,
    pub(super) samples_per_channel: usize,
    /// The mixing metadata of the frame (what FFmpeg's decoder attaches as `AV_FRAME_DATA_DOWNMIX_INFO`, or the
    /// libswresample defaults for a decoder that attaches none).
    pub(super) downmix: Option<DownmixInfo>,
}

impl Decoder {
    pub(super) fn new(codec: SourceCodec) -> Result<Self> {
        match codec {
            SourceCodec::Ac3 => Ac3Decoder::new(DecoderOptions::default())
                .map(|d| Self::Ac3(Box::new(d)))
                .map_err(|_| Error::Unsupported("the AC-3 decoder could not be created")),
            SourceCodec::Dts => DcaDecoder::new()
                .map(|d| Self::Dts(Box::new(d)))
                .map_err(|_| Error::Unsupported("the DTS decoder could not be created")),
            SourceCodec::Mp3 => Ok(Self::Mp3(Box::default())),
            SourceCodec::TrueHd => Ok(Self::TrueHd(Box::default())),
            SourceCodec::Flac(format) => Ok(Self::Flac(format)),
            SourceCodec::Aac {
                sample_rate,
                channel_config,
            } => AacDecoder::new(sample_rate, channel_config)
                .map(|decoder| Self::Aac {
                    decoder: Box::new(decoder),
                    sample_rate,
                })
                .ok_or(Error::Unsupported("the AAC-LC decoder could not be created")),
        }
    }

    /// Decodes a packet with one frame, or skips TrueHD packets before a restart point.
    pub(super) fn decode(&mut self, bytes: &[u8]) -> Result<Option<SourceFrame>> {
        let frame = match self {
            Self::TrueHd(decoder) => return decoder.decode(bytes),
            Self::Ac3(decoder) => {
                let decoded = decoder
                    .decode(bytes)
                    .map_err(|_| Error::Unsupported("AC-3 audio the decoder refuses"))?;
                let frame = decoded
                    .frame
                    .ok_or(Error::Unsupported("an audio packet without a frame"))?;
                if decoded.consumed != bytes.len() || frame.damaged {
                    return Err(Error::Unsupported("an audio packet that is not one whole frame"));
                }
                let Pcm::Float(planes) = frame.pcm else {
                    return Err(Error::Unsupported("audio that is not float"));
                };
                SourceFrame {
                    planes,
                    channel_layout: frame.channel_layout,
                    sample_rate: frame.sample_rate,
                    samples_per_channel: frame.samples_per_channel,
                    downmix: frame.downmix,
                }
            }
            Self::Mp3(decoder) => {
                let frame = decoder
                    .decode(bytes)
                    .map_err(|_| Error::Unsupported("MP3 audio outside the decoder subset"))?;
                let channel_layout = default_layout(frame.planes.len() as u32)
                    .ok_or(Error::Unsupported("an MP3 layout outside the transcode subset"))?;
                SourceFrame {
                    samples_per_channel: frame.planes.first().map_or(0, Vec::len),
                    planes: frame.planes,
                    channel_layout,
                    sample_rate: frame.sample_rate,
                    downmix: Some(DEFAULT_DOWNMIX),
                }
            }
            Self::Flac(format) => {
                let frame = flac::decode_frame(bytes, *format)
                    .filter(|frame| frame.consumed == bytes.len())
                    .ok_or(Error::Unsupported("a FLAC packet that is not one supported frame"))?;
                let channel_layout = default_layout(u32::from(format.channels))
                    .ok_or(Error::Unsupported("a FLAC channel layout the encoder does not handle"))?;
                let scale = (1_u32 << (format.bits_per_sample - 1)) as f32;
                let planes = frame
                    .planes
                    .into_iter()
                    .map(|plane| plane.into_iter().map(|sample| sample as f32 / scale).collect())
                    .collect();
                SourceFrame {
                    planes,
                    channel_layout,
                    sample_rate: format.sample_rate,
                    samples_per_channel: frame.samples_per_channel,
                    // FLAC carries no downmix side data, so libswresample takes its defaults.
                    downmix: Some(DEFAULT_DOWNMIX),
                }
            }
            Self::Dts(decoder) => {
                let frame = decoder
                    .decode(bytes)
                    .map_err(|_| Error::Unsupported("DTS audio the decoder refuses"))?;
                // Lt/Rt stereo carries the matrix-encoding flag and no other change for stereo output; a surround mix of
                // such a frame cannot occur (the arrangement has two channels).
                SourceFrame {
                    planes: frame.planes,
                    channel_layout: frame.channel_layout,
                    sample_rate: frame.sample_rate,
                    samples_per_channel: frame.samples_per_channel,
                    downmix: Some(DEFAULT_DOWNMIX),
                }
            }
            Self::Aac { decoder, sample_rate } => {
                let planes = decoder
                    .decode(bytes)
                    .ok_or(Error::Unsupported("an AAC packet outside the plain LC subset"))?;
                let layout = default_layout(planes.len() as u32)
                    .ok_or(Error::Unsupported("an AAC layout outside the transcode subset"))?;
                SourceFrame {
                    planes,
                    channel_layout: layout,
                    sample_rate: *sample_rate,
                    samples_per_channel: AAC_FRAME_SAMPLES,
                    downmix: Some(DEFAULT_DOWNMIX),
                }
            }
        };
        Ok(Some(frame))
    }
}

/// Validates the whole mapped Layer III track before HLS opens its output files.
///
/// # Errors
/// A missing, unsupported or malformed MP3 packet, or a read failure.
pub fn validate_mp3_source(
    packets: &mut dyn PacketSource,
    source: &mut dyn ByteSource,
    audio: usize,
    timing: SourceTiming,
) -> Result<()> {
    // Maximum across the supported MPEG-1, MPEG-2 and MPEG-2.5 bitrate/rate pairs plus padding.
    let mut buffer = [0; 1441];
    let mut decoder = Decoder::new(SourceCodec::Mp3)?;
    let mut samples = 0i128;
    let (mut first_min, mut first_max) = (i128::MIN, i128::MAX);
    while let Some(packet) = packets.next_packet()? {
        if packet.stream != audio {
            continue;
        }
        let size = usize::try_from(packet.data.size).map_err(|_| Error::Unsupported("an MP3 packet size"))?;
        let bytes = buffer
            .get_mut(..size)
            .ok_or(Error::Unsupported("an oversized MP3 packet"))?;
        source.read_exact_at(packet.data.offset, bytes)?;
        let frame = decoder
            .decode(bytes)?
            .ok_or(Error::Unsupported("an MP3 packet without a frame"))?;
        let tick = i128::from(
            packet
                .pts
                .ok_or(Error::Unsupported("an MP3 packet without a timestamp"))?,
        );
        let (origin, margin) = match timing {
            SourceTiming::Samples => (tick - samples, 0),
            SourceTiming::Ticks { tick_ns, .. } if (1..=1_000_000_000).contains(&tick_ns) => {
                let scale = i128::from(tick_ns) * i128::from(frame.sample_rate);
                (tick * scale - samples * 1_000_000_000, scale / 2)
            }
            _ => return Err(Error::Unsupported("an MP3 track with an unsupported time base")),
        };
        first_min = first_min.max(origin - margin);
        first_max = first_max.min(origin + margin);
        if first_min > first_max {
            return Err(Error::Unsupported("a discontinuity in MP3 packet timestamps"));
        }
        samples += frame.samples_per_channel as i128;
    }
    if samples == 0 {
        return Err(Error::Unsupported("an empty MP3 track"));
    }
    Ok(())
}

/// The running encoder.
enum Encoder {
    Ac3(Box<Ac3Encoder>),
    Aac(Box<AacEncoder>),
}

impl Encoder {
    /// Samples per frame.
    fn frame_samples(&self) -> usize {
        match self {
            Self::Ac3(encoder) => encoder.frame_samples(),
            Self::Aac(_) => AAC_FRAME_SAMPLES,
        }
    }

    /// How far before the first sample waiting the next packet can be dated: the encoder's delay, and for AAC the
    /// frame it holds back as well.
    fn floor_lag(&self) -> i64 {
        match self {
            Self::Ac3(e) => i64::try_from(e.initial_padding()).unwrap_or(0),
            Self::Aac(_) => AAC_DELAY + AAC_FRAME_SAMPLES as i64,
        }
    }

    fn bit_rate(&self) -> u32 {
        match self {
            Self::Ac3(e) => e.bit_rate(),
            Self::Aac(e) => u32::try_from(e.bit_rate()).unwrap_or(u32::MAX),
        }
    }
}

/// What the command asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ac3Params {
    /// The codec of the audio that is decoded.
    pub source: SourceCodec,
    /// The encoder.
    pub codec: OutputCodec,
    /// `-ac`: 1, 2 or 6.
    pub channels: u32,
    /// `-ab` in bits per second.
    pub bit_rate: u32,
    /// `-ar`: the requested output sample rate, or automatic encoder negotiation.
    pub sample_rate: Option<u32>,
    /// `-af volume=<n>`: every decoded sample times this single-precision gain before the channel mix
    /// (`vector_fmul_scalar` of `libavutil/float_dsp.c`, as `af_volume.c` calls it for float samples); `None` for none
    /// (a gain of exactly 1 passes the frame through).
    pub volume: Option<Gain>,
}

impl Ac3Params {
    /// The requested rate, or the closest rate the encoder advertises (filter format negotiation).
    pub fn output_rate(self, input_rate: u32) -> u32 {
        self.sample_rate.unwrap_or_else(|| {
            self.codec
                .rates()
                .iter()
                .copied()
                .min_by_key(|rate| rate.abs_diff(input_rate))
                .unwrap_or(input_rate)
        })
    }
}

/// How the source's audio times reach the decoder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceTiming {
    /// The packets' times are in samples (MP4/MOV): a negative first time is the edit list's skip.
    Samples,
    /// Standalone MP3 in samples with the decoder delay and discard-padding window from the Xing or Info frame.
    Gapless {
        /// First valid decoded sample on the unshifted packet clock.
        first: i64,
        /// End of valid decoded audio on the unshifted packet clock.
        end: i64,
    },
    /// Matroska: the packets' times are the muxer's sample counts (`av_rescale_delta` of the block's ticks, for a frame of
    /// `mux_duration` samples, 0 for none). The decoder side redoes the reference's own conversion from the ticks:
    /// the demuxer's `skip_samples` (the track's `CodecDelay`, none after a seek) moves the frame's time by
    /// `skip_samples` rounded to ticks, and `fftools/ffmpeg_dec.c` converts that with `av_rescale_delta` over the
    /// decoded frame's length.
    Ticks {
        /// Nanoseconds per tick of the file (`TimestampScale`).
        tick_ns: u64,
        /// `CodecDelay` in samples: dropped from the first decoded frame unless the run starts with a seek.
        skip_samples: u32,
        /// The frame length the muxer-side rescale used.
        mux_duration: i64,
    },
}

/// How the source's audio times are read: the rule, and for Matroska a second reader of the audio track.
pub struct SourceClock {
    /// The rule.
    pub timing: SourceTiming,
    /// Matroska: the audio track read a second time, for the blocks' own ticks ([`SourceTiming::Ticks`]).
    pub raw: Option<Box<dyn PacketSource>>,
    /// On sample clocks: the shift the command line tool already added to every packet
    /// time (`ts_offset` without `-copyts`: minus the start time and the `-ss`; 0 with `-copyts`). The edit list's skip
    /// at the start is found on the time before that shift (VID-03).
    pub pts_shift: i64,
}

/// The newest encoded frames and the file they overlay.
struct Store {
    real: Box<dyn ByteSource>,
    /// Frames as (virtual offset, bytes), oldest first.
    frames: VecDeque<(u64, Vec<u8>)>,
    next_offset: u64,
    held: usize,
}

impl Store {
    fn push(&mut self, bytes: Vec<u8>) -> Result<ByteRange> {
        let size = u32::try_from(bytes.len()).map_err(|_| Error::Unsupported("an encoded frame that is too large"))?;
        let offset = self.next_offset;
        self.next_offset = offset
            .checked_add(u64::from(size))
            .ok_or(Error::Unsupported("too many encoded bytes"))?;
        self.held += bytes.len();
        self.frames.push_back((offset, bytes));
        while self.held > WINDOW_BYTES && self.frames.len() > 1 {
            if let Some((_, old)) = self.frames.pop_front() {
                self.held -= old.len();
            }
        }
        Ok(ByteRange { offset, size })
    }

    fn read(&mut self, offset: u64, buf: &mut [u8]) -> Result<()> {
        if offset < VIRTUAL_BASE {
            return self.real.read_exact_at(offset, buf);
        }
        let gone = || Error::Malformed(Malformed::new(offset, "an encoded frame that is no longer held"));
        // The frames are contiguous, so the range may span several of them.
        let mut done = 0usize;
        let mut at = offset;
        while done < buf.len() {
            let index = self.frames.partition_point(|(start, _)| *start <= at).checked_sub(1);
            let (start, bytes) = index.and_then(|i| self.frames.get(i)).ok_or_else(gone)?;
            let skip = usize::try_from(at - start).map_err(|_| gone())?;
            let available = bytes.get(skip..).ok_or_else(gone)?;
            let take = available.len().min(buf.len() - done);
            if take == 0 {
                return Err(gone());
            }
            let target = buf.get_mut(done..done + take).ok_or_else(gone)?;
            target.copy_from_slice(available.get(..take).ok_or_else(gone)?);
            done += take;
            at += take as u64;
        }
        Ok(())
    }
}

/// The byte source of a run with transcoded audio: the input file, plus the encoded frames above [`VIRTUAL_BASE`].
pub struct OverlaySource {
    store: Rc<RefCell<Store>>,
    len: u64,
}

impl ByteSource for OverlaySource {
    fn len(&self) -> u64 {
        self.len
    }

    fn read_exact_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<()> {
        self.store.borrow_mut().read(offset, buf)
    }
}

/// Decoder priming, the Matroska audio clock and the input seek trim shared by the audio outputs.
pub(super) struct AudioTiming {
    audio: usize,
    /// The input `-ss` in microseconds: the decoded samples before it are dropped (`atrim`).
    trim_start_us: Option<i64>,
    /// Where the next source packet must start (`None` before the first one).
    next_source_pts: Option<i64>,
    timing: SourceTiming,
    /// Matroska: the muxer-side `av_rescale_delta` state, to prove the ticks recovered from the packets' times.
    mux_last: Option<i64>,
    /// Matroska: the audio track read a second time, for the blocks' own ticks.
    raw: Option<Box<dyn PacketSource>>,
    /// Matroska: the command's input offset in ticks, known from the first packet.
    offset_ticks: Option<i64>,
    /// TrueHD parser timestamp from the first packet waiting for a major sync after a seek.
    pending_truehd_tick: Option<i64>,
    /// Matroska: `dp->last_filter_in_rescale_delta` of `ffmpeg_dec.c`.
    dec_last: Option<i64>,
    /// See [`SourceClock::pts_shift`].
    pts_shift: i64,
}

impl AudioTiming {
    pub(super) fn new(audio: usize, clock: SourceClock, trim_start_us: Option<i64>) -> Self {
        let SourceClock { timing, raw, pts_shift } = clock;
        Self {
            audio,
            timing,
            raw,
            pts_shift,
            trim_start_us,
            next_source_pts: None,
            mux_last: None,
            offset_ticks: None,
            pending_truehd_tick: None,
            dec_last: None,
        }
    }

    /// The tick of the audio block whose frame starts at `offset` in the file (Matroska), read from the second reader.
    fn raw_tick(&mut self, offset: u64) -> Result<i64> {
        let raw = self
            .raw
            .as_mut()
            .ok_or(Error::Unsupported("no second reader for the audio times"))?;
        while let Some(candidate) = raw.next_packet()? {
            if candidate.stream != self.audio || candidate.data.offset < offset {
                continue;
            }
            if candidate.data.offset > offset {
                break;
            }
            return Ok(candidate.pts.unwrap_or(candidate.dts));
        }
        Err(Error::Unsupported("an audio block the second reader does not find"))
    }
}

/// A packet source that re-encodes one stream's AC-3 or E-AC-3 packets to AC-3 and passes the others through.
pub struct Ac3TranscodeSource {
    inner: Box<dyn PacketSource>,
    audio: usize,
    /// Ticks per second of every stream (the packets' time bases are `1/ticks`).
    ticks: Vec<(usize, u64)>,
    store: Rc<RefCell<Store>>,
    params: Ac3Params,
    decoder: Decoder,
    /// The 5.1 to stereo matrix, set by the first frame when the command asks for two channels of a 5.1 source.
    mix: Option<Mix6to2>,
    encoder: Option<Encoder>,
    resampler: Option<FloatResampler>,
    /// Next resampler output time, including when a short input block released no samples.
    resample_end_pts: i64,
    input_rate: u32,
    /// Decoded samples not yet encoded, one vector per channel.
    fifo: Vec<Vec<f32>>,
    /// Presentation time (in the audio time base) of the first sample in `fifo`; meaningful once `started`.
    fifo_pts: i64,
    /// The decoded frames in `fifo` (length, time of the first sample left): the encoder's frame takes the time of the
    /// decoded frame holding its first sample (`take_samples` in `libavfilter/avfilter.c`), so a jump between two decoded
    /// frames shows in the output times.
    chunks: VecDeque<(i64, i64)>,
    /// The time after the last sample appended to `fifo`.
    tail_pts: i64,
    /// Some sample has been kept (none is before the input `-ss`).
    started: bool,
    audio_timing: AudioTiming,
    sample_rate: u32,
    /// Output waiting for its turn, sorted by decode time.
    queue: VecDeque<Packet>,
    /// The latest decode time of a video packet read from the input, in microseconds: no later one is earlier.
    video_floor_us: i128,
    /// The decode time of the next audio frame to be encoded, in microseconds: no later one is earlier.
    audio_floor_us: i128,
    inner_done: bool,
    first_entry: Option<Vec<u8>>,
}

impl Ac3TranscodeSource {
    /// Opens the transcoding of stream `audio`. `real` is a second reader of the input (the one the packets point
    /// into), `ticks` the time scale of each mapped stream. The first audio frame is encoded before this returns, so
    /// [`sample_entry`](Self::sample_entry) is known.
    ///
    /// # Errors
    ///
    /// [`Error::Unsupported`] for anything the engine does not reproduce (a layout other than the default of the
    /// requested channel count, a time scale other than the sample rate, a rate AC-3 does not have, a bit rate the
    /// encoder refuses); the source's errors while it is read. `trim_start_us` is the command's input `-ss`: FFmpeg
    /// decodes from the key frame before it and cuts the decoded audio at the sample.
    pub fn open(
        inner: Box<dyn PacketSource>,
        audio: usize,
        real: Box<dyn ByteSource>,
        ticks: Vec<(usize, u64)>,
        params: Ac3Params,
        trim_start_us: Option<i64>,
        clock: SourceClock,
    ) -> Result<(Self, OverlaySource)> {
        let len = real.len();
        let store = Rc::new(RefCell::new(Store {
            real,
            frames: VecDeque::new(),
            next_offset: VIRTUAL_BASE,
            held: 0,
        }));
        let decoder = Decoder::new(params.source)?;
        let video_floor_us = if ticks.iter().all(|&(stream, _)| stream == audio) {
            i128::MAX
        } else {
            i128::MIN
        };
        let mut source = Self {
            inner,
            audio,
            ticks,
            store: Rc::clone(&store),
            params,
            decoder,
            mix: None,
            encoder: None,
            resampler: None,
            resample_end_pts: 0,
            input_rate: 0,
            fifo: Vec::new(),
            fifo_pts: 0,
            chunks: VecDeque::new(),
            tail_pts: 0,
            started: false,
            audio_timing: AudioTiming::new(audio, clock, trim_start_us),
            sample_rate: 0,
            queue: VecDeque::new(),
            video_floor_us,
            audio_floor_us: i128::MIN,
            inner_done: false,
            first_entry: None,
        };
        let aac = matches!(params.source, SourceCodec::Aac { .. });
        while !source.inner_done && (source.first_entry.is_none() || aac && !source.started) {
            source.step()?;
        }
        if source.first_entry.is_none() || aac && !source.started {
            return Err(Error::Unsupported("audio too short to encode"));
        }
        Ok((source, OverlaySource { store, len }))
    }

    /// Checks the first fragment on a copied-video AC-3 run. Successful lookahead is replayed in mux order.
    ///
    /// # Errors
    ///
    /// MOV needs an AC-3 packet to write `dac3` (`movenc.c:415–427`). A seek can leave only video before the
    /// first HLS cut, where FFmpeg tries to flush the init (`hlsenc.c:2504–2519`). Such a run must fall back.
    pub fn check_ac3_init(&mut self, hls_time_us: u64, video_time_base: Rational) -> Result<()> {
        self.first_fragment_audio(hls_time_us, Some(video_time_base), 1)
            .map(|_| ())
    }

    /// Prepares the E-AC-3 `dec3` from the frames available at the first HLS cut.
    ///
    /// # Errors
    ///
    /// A cut without encoded audio, an unreadable encoded packet, or a packet outside the supported E-AC-3 shape.
    pub fn prepare_eac3_init(&mut self, hls_time_us: u64, video_time_base: Option<Rational>) -> Result<()> {
        // `ac3_adjust_frame_size` starts with the short frame. If the bit rate needs alternating sizes, the
        // second frame already has the maximum size. MOV's `handle_eac3` uses the largest rate seen before moov.
        let ranges = self.first_fragment_audio(hls_time_us, video_time_base, 2)?;
        let store = self.store.borrow();
        let packets = ranges
            .iter()
            .map(|range| {
                store
                    .frames
                    .iter()
                    .find_map(|(offset, bytes)| (*offset == range.offset).then_some(bytes.as_slice()))
                    .ok_or(Error::Unsupported("an E-AC-3 init packet is no longer available"))
            })
            .collect::<Result<Vec<_>>>()?;
        self.first_entry = Some(eac3_entry(&packets, None)?.0);
        Ok(())
    }

    /// Looks ahead only as far as the audio needed for the sample entry or the first cut, and replays the prefix.
    fn first_fragment_audio(
        &mut self,
        hls_time_us: u64,
        video_time_base: Option<Rational>,
        count: usize,
    ) -> Result<Vec<ByteRange>> {
        let mut segmenter = Segmenter::new(hls_time_us, 0, video_time_base.is_some());
        let audio_time_base = Rational {
            num: 1,
            den: u64::from(self.sample_rate),
        };
        let mut prefix = Vec::new();
        let mut audio = Vec::with_capacity(count);
        while let Some(packet) = self.next_packet()? {
            if prefix.len() == MAX_QUEUED_PACKETS {
                return Err(Error::Unsupported("too many packets before the first audio fragment"));
            }
            prefix.push(packet);
            let is_video = packet.stream != self.audio;
            let info = PacketInfo {
                is_video,
                keyframe: packet.keyframe,
                pts: packet.pts,
                time_base: if is_video {
                    video_time_base.ok_or(Error::Unsupported("a video packet without its time base"))?
                } else {
                    audio_time_base
                },
            };
            if matches!(segmenter.push(&info), Decision::Cut { .. }) {
                break;
            }
            if !is_video {
                audio.push(packet.data);
                if audio.len() == count {
                    break;
                }
            }
        }
        if audio.is_empty() {
            return Err(Error::Unsupported(match self.params.codec {
                OutputCodec::Eac3 => "an initial HLS fragment without E-AC-3 packets",
                _ => "an initial HLS fragment without AC-3 packets (REMUX-03)",
            }));
        }
        for packet in prefix.into_iter().rev() {
            self.queue.push_front(packet);
        }
        Ok(audio)
    }

    /// The encoded stream's sample entry. The mux sets the `btrt` rates from [`Self::bit_rate`].
    pub fn sample_entry(&self) -> Option<&[u8]> {
        self.first_entry.as_deref()
    }

    /// The encoder's bit rate in bits per second (what the `btrt` box says).
    pub fn bit_rate(&self) -> Option<u32> {
        self.encoder.as_ref().map(Encoder::bit_rate)
    }

    /// The sample rate of the encoded stream.
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    fn ticks_of(&self, stream: usize) -> u64 {
        self.ticks
            .iter()
            .find(|(s, _)| *s == stream)
            .map_or(1_000_000, |(_, t)| *t)
    }

    fn micros(&self, stream: usize, value: i64) -> i128 {
        i128::from(value) * 1_000_000 / i128::from(self.ticks_of(stream).max(1))
    }

    /// Reads and handles one input packet.
    fn step(&mut self) -> Result<()> {
        let Some(packet) = self.inner.next_packet()? else {
            self.inner_done = true;
            return self.finish();
        };
        if self.queue.len() >= MAX_QUEUED_PACKETS {
            return Err(Error::Unsupported("too many packets wait for the audio"));
        }
        if packet.stream != self.audio {
            self.video_floor_us = self.video_floor_us.max(self.micros(packet.stream, packet.dts));
            self.insert_in_decode_order(packet);
            return Ok(());
        }
        self.decode(packet)?;
        self.set_audio_floor();
        Ok(())
    }

    /// Notes when the next audio frame will be: the first sample waiting, less the encoder's delay.
    fn set_audio_floor(&mut self) {
        if !self.started {
            return;
        }
        let padding = self.encoder.as_ref().map_or(0, Encoder::floor_lag);
        let mut next = self.fifo_pts.saturating_sub(padding);
        if self.audio_timing.timing != SourceTiming::Samples {
            // Times may jump by less than a decoded frame's worth between two frames.
            next = next.saturating_sub(MAX_JUMP);
        }
        self.audio_floor_us = self.micros(self.audio, next);
    }

    fn decode(&mut self, packet: Packet) -> Result<()> {
        let size = usize::try_from(packet.data.size).map_err(|_| Error::Unsupported("a packet that is too large"))?;
        if matches!(self.params.source, SourceCodec::TrueHd) && size > truehd::MAX_UNIT_BYTES {
            return Err(Error::Unsupported("a TrueHD packet above the access unit size limit"));
        }
        if matches!(self.params.source, SourceCodec::Flac(_)) && size > flac::MAX_FRAME_BYTES {
            return Err(Error::Unsupported("a FLAC frame above the decoder's buffer limit"));
        }
        let aac = matches!(self.params.source, SourceCodec::Aac { .. });
        if aac && size > MAX_AAC_PACKET_BYTES {
            return Err(Error::Unsupported("an AAC frame above the decoder's buffer limit"));
        }
        let mut bytes = vec![0u8; size];
        self.store.borrow_mut().read(packet.data.offset, &mut bytes)?;
        let Some(frame) = self.decoder.decode(&bytes)? else {
            self.audio_timing.place(packet, 48_000, 0, false)?;
            return Ok(());
        };
        let planes = frame.planes;
        let planes = match self.params.volume {
            Some(gain) => gain.apply(&planes),
            None => planes,
        };
        let layout = if frame.channel_layout == LAYOUT_5POINT1 && self.params.channels == 2 {
            let mix = frame
                .downmix
                .as_ref()
                .and_then(Mix6to2::from_info)
                .ok_or(Error::Unsupported("a 5.1 downmix the engine does not reproduce"))?;
            // FFmpeg configures its rematrix once, from the first frame's metadata; a stream that changes it is not served.
            if *self.mix.get_or_insert(mix) != mix {
                return Err(Error::Unsupported("downmix levels that change"));
            }
            LAYOUT_STEREO
        } else if frame.channel_layout != default_layout(self.params.channels).unwrap_or(0)
            || planes.len() != self.params.channels as usize
        {
            return Err(Error::Unsupported("a channel layout other than the requested one"));
        } else {
            frame.channel_layout
        };
        if self.encoder.is_none() {
            self.input_rate = frame.sample_rate;
            self.sample_rate = self.params.output_rate(frame.sample_rate);
            if u64::from(frame.sample_rate) != self.ticks_of(self.audio) {
                return Err(Error::Unsupported("an audio time scale other than the sample rate"));
            }
            if self.sample_rate != frame.sample_rate {
                self.resampler = Some(
                    FloatResampler::new(frame.sample_rate, self.sample_rate, planes.len())
                        .map_err(|_| Error::Unsupported("a sample rate conversion outside the scalar filter"))?,
                );
                let (_, ticks) = self
                    .ticks
                    .iter_mut()
                    .find(|(stream, _)| *stream == self.audio)
                    .ok_or(Error::Unsupported("no audio time base"))?;
                *ticks = u64::from(self.sample_rate);
            }
            self.encoder = Some(match self.params.codec {
                OutputCodec::Ac3 | OutputCodec::Eac3 => {
                    let mut options = EncoderOptions::new(Precision::Float, self.sample_rate, layout);
                    options.bit_rate = self.params.bit_rate;
                    if self.params.codec == OutputCodec::Eac3 {
                        options.codec = Codec::Eac3;
                    }
                    let encoder = Ac3Encoder::new(options)
                        .map_err(|_| Error::Unsupported("the AC-3 family encoder refuses the stream"))?;
                    if encoder.frame_samples() != FRAME_SAMPLES {
                        return Err(Error::Unsupported("an E-AC-3 output frame with fewer than six blocks"));
                    }
                    Encoder::Ac3(Box::new(encoder))
                }
                OutputCodec::Aac => {
                    let layout = if layout == LAYOUT_5POINT1 {
                        LAYOUT_5POINT1_BACK
                    } else {
                        layout
                    };
                    let encoder = AacEncoder::new(self.sample_rate, layout, i64::from(self.params.bit_rate))
                        .map_err(|_| Error::Unsupported("the AAC encoder refuses the stream"))?;
                    let channels = u32::try_from(encoder.channels()).map_err(|_| Error::Unsupported("channels"))?;
                    self.first_entry = Some(aac_entry(encoder.extradata(), channels, self.sample_rate)?);
                    Encoder::Aac(Box::new(encoder))
                }
            });
            self.fifo = vec![Vec::new(); self.params.channels as usize];
        } else if frame.sample_rate != self.input_rate {
            return Err(Error::Unsupported("a sample rate that changes"));
        }
        let samples = frame.samples_per_channel;
        let Some((start, from, to)) = self.audio_timing.place(packet, frame.sample_rate, samples, aac)? else {
            return Ok(());
        };
        let overflow = || Error::Unsupported("a timestamp that does not fit");
        if let Some(resampler) = &mut self.resampler {
            let input: Vec<_> = planes
                .iter()
                .map(|plane| plane.get(from..to))
                .collect::<Option<_>>()
                .ok_or(Error::Unsupported("a short decoded frame"))?;
            let start = resampler.output_pts(start).ok_or_else(overflow)?;
            let output = resampler
                .push(&input)
                .map_err(|_| Error::Unsupported("a decoded frame outside the scalar filter"))?;
            let count = output.first().map_or(0, Vec::len);
            self.resample_end_pts = start.checked_add(count as i64).ok_or_else(overflow)?;
            self.append_mixed(output, start, 0, count)
        } else {
            self.append_mixed(planes, start, from, to)
        }
    }
}

impl AudioTiming {
    pub(super) fn place(
        &mut self,
        packet: Packet,
        rate: u32,
        samples: usize,
        aac: bool,
    ) -> Result<Option<(i64, usize, usize)>> {
        let count = i64::try_from(samples).map_err(|_| Error::Unsupported("a frame that is too long"))?;
        let overflow = || Error::Unsupported("a timestamp that does not fit");
        let pts = packet.pts.unwrap_or(packet.dts);
        // Where this frame starts once the samples the container asks to skip are gone, and which of its samples stay.
        let mut to = samples;
        let (mut start, mut from) = if let SourceTiming::Gapless { first, end } = self.timing {
            let start = pts.max(first.checked_add(self.pts_shift).ok_or_else(overflow)?);
            let stop = pts
                .checked_add(count)
                .ok_or_else(overflow)?
                .min(end.checked_add(self.pts_shift).ok_or_else(overflow)?);
            if start >= stop {
                return Ok(None);
            }
            to = usize::try_from(stop - pts).map_err(|_| overflow())?;
            (start, usize::try_from(start - pts).map_err(|_| overflow())?)
        } else if let SourceTiming::Ticks {
            tick_ns,
            skip_samples,
            mux_duration,
        } = self.timing
        {
            let rate = u64::from(rate);
            // The block's tick: the file's own (`raw` reads the audio track a second time), moved by the command's input
            // offset, which the first packet shows (its sample count is the tick rescaled to nearest). The muxer-side
            // conversion of the packets' times must then reproduce them, or the stream is not served.
            let raw_tick = self.raw_tick(packet.data.offset)?;
            let offset_ticks = match self.offset_ticks {
                Some(offset) => offset,
                None => {
                    let unit = i128::from(tick_ns) * i128::from(rate);
                    let numerator = i128::from(pts) * 1_000_000_000;
                    let first = (numerator + if numerator >= 0 { unit / 2 } else { -(unit / 2) }) / unit.max(1);
                    let offset = i64::try_from(first)
                        .map_err(|_| overflow())?
                        .checked_sub(raw_tick)
                        .ok_or_else(overflow)?;
                    self.offset_ticks = Some(offset);
                    offset
                }
            };
            let ticks = raw_tick.checked_add(offset_ticks).ok_or_else(overflow)?;
            if rescale_delta(ticks, tick_ns, rate, mux_duration, &mut self.mux_last) != Some(pts) {
                return Err(Error::Unsupported("audio times the engine cannot take back to ticks"));
            }
            // FFmpeg's MLP parser keeps the first buffered timestamp while it scans for major sync after a seek.
            // Its usual gap detection then resets the sample clock on the next access unit, if necessary.
            if count == 0 {
                self.pending_truehd_tick.get_or_insert(ticks);
                return Ok(None);
            }
            let ticks = self.pending_truehd_tick.take().unwrap_or(ticks);
            // The demuxer injects the skip into the first packet read; measured: it applies after a seek as well (`-ss`).
            let first = self.dec_last.is_none() && self.next_source_pts.is_none();
            let skip = if first { i64::from(skip_samples) } else { 0 };
            // `decode.c:358–391`: decode the complete priming frame for overlap, then discard its samples.
            if aac && skip == count {
                self.next_source_pts = Some(pts.checked_add(count).ok_or_else(overflow)?);
                return Ok(None);
            }
            if skip >= count {
                return Err(Error::Unsupported("a first frame that is skipped whole"));
            }
            // `decode.c`: the frame's time moves by the skipped samples in ticks (`av_rescale_q`, to nearest).
            let moved = if skip == 0 {
                0
            } else {
                let ns = i128::from(skip) * 1_000_000_000 * 2 + i128::from(rate) * i128::from(tick_ns);
                i64::try_from(ns / (i128::from(rate) * i128::from(tick_ns) * 2)).map_err(|_| overflow())?
            };
            let frame_ticks = ticks.checked_add(moved).ok_or_else(overflow)?;
            let kept = count - skip;
            // `audio_ts_process`: a gap in the times restarts the conversion.
            if let Some(last) = self.next_source_pts {
                let predicted = last;
                let limit = {
                    let n = i128::from(predicted) * 1_000_000_000;
                    let u = i128::from(rate) * i128::from(tick_ns);
                    i64::try_from(-((-n).div_euclid(u.max(1)))).map_err(|_| overflow())?
                };
                if frame_ticks > limit {
                    self.dec_last = None;
                }
            }
            let at = rescale_delta(frame_ticks, tick_ns, rate, kept, &mut self.dec_last).ok_or_else(overflow)?;
            self.next_source_pts = Some(at.checked_add(kept).ok_or_else(overflow)?);
            (at, usize::try_from(skip).map_err(|_| overflow())?)
        } else {
            match self.next_source_pts {
                None => {
                    // The edit list of an MP4 that starts inside the first frame: FFmpeg's decoder drops these samples
                    // and moves the frame's time forward by as many (on the file's own time, before any input shift).
                    let unshifted = pts.checked_sub(self.pts_shift).ok_or_else(overflow)?;
                    let skip = if unshifted < 0 {
                        unshifted.checked_neg().ok_or_else(overflow)?
                    } else {
                        0
                    };
                    // `decode.c:358–391`: decode the complete priming frame for overlap, then discard its samples.
                    if aac && skip == count {
                        self.next_source_pts = Some(pts.checked_add(count).ok_or_else(overflow)?);
                        return Ok(None);
                    }
                    if skip >= count {
                        return Err(Error::Unsupported("a first frame that is skipped whole"));
                    }
                    (
                        pts.checked_add(skip).ok_or_else(overflow)?,
                        usize::try_from(skip).map_err(|_| overflow())?,
                    )
                }
                Some(expected) if expected == pts => (pts, 0),
                Some(_) => {
                    return Err(Error::Unsupported(
                        "audio that does not continue where the last packet ended",
                    ));
                }
            }
        };
        if self.timing == SourceTiming::Samples {
            self.next_source_pts = Some(pts.checked_add(count).ok_or_else(overflow)?);
        }
        if let Some(trim_us) = self.trim_start_us {
            // `atrim=start=`: the first sample at or after the cut stays (the cut in ticks of `1/rate`, rounded).
            let cut = i128::from(trim_us) * i128::from(rate);
            let cut =
                i64::try_from((cut + if cut >= 0 { 500_000 } else { -500_000 }) / 1_000_000).map_err(|_| overflow())?;
            let kept = i64::try_from(to - from).map_err(|_| overflow())?;
            if start.checked_add(kept).ok_or_else(overflow)? <= cut {
                return Ok(None);
            }
            if start < cut {
                from += usize::try_from(cut - start).map_err(|_| overflow())?;
                start = cut;
            }
        }
        Ok(Some((start, from, to)))
    }
}

impl Ac3TranscodeSource {
    fn append_mixed(&mut self, planes: Vec<Vec<f32>>, start: i64, from: usize, to: usize) -> Result<()> {
        if from == to {
            return Ok(());
        }
        let overflow = || Error::Unsupported("a timestamp that does not fit");
        let kept = i64::try_from(to - from).map_err(|_| overflow())?;
        if !self.started {
            self.started = true;
            self.fifo_pts = start;
        } else if start.abs_diff(self.tail_pts) >= MAX_JUMP.unsigned_abs() {
            return Err(Error::Unsupported("audio times that jump by a whole frame"));
        }
        if self.chunks.is_empty() {
            self.fifo_pts = start;
        }
        self.chunks.push_back((kept, start));
        self.tail_pts = start.checked_add(kept).ok_or_else(overflow)?;
        // libswresample sets resample_first when reducing the channel count. Apply the matrix
        // after filtering in that case, preserving its scalar floating-point operation order.
        let planes = match self.mix {
            Some(mix) => mix.apply(&planes).map_err(Error::Unsupported)?,
            None => planes,
        };
        self.append(&planes, from, to)?;
        self.encode_full_frames()
    }

    fn append(&mut self, planes: &[Vec<f32>], from: usize, to: usize) -> Result<()> {
        for (fifo, plane) in self.fifo.iter_mut().zip(planes) {
            let part = plane.get(from..to).ok_or(Error::Unsupported("a short decoded frame"))?;
            fifo.extend_from_slice(part);
        }
        Ok(())
    }

    fn encode_full_frames(&mut self) -> Result<()> {
        let frame = self.encoder.as_ref().map_or(FRAME_SAMPLES, Encoder::frame_samples);
        while self.fifo.first().is_some_and(|p| p.len() >= frame) {
            self.encode(frame)?;
        }
        if self.fifo.first().is_some_and(|p| p.len() > MAX_FIFO_SAMPLES) {
            return Err(Error::Unsupported("too many audio samples waiting"));
        }
        Ok(())
    }

    /// Encodes the first `count` samples of the FIFO as one frame.
    fn encode(&mut self, count: usize) -> Result<()> {
        let encoder = self.encoder.as_mut().ok_or(Error::Unsupported("no encoder"))?;
        let planes: Vec<&[f32]> = self.fifo.iter().filter_map(|p| p.get(..count)).collect();
        let first = self.fifo_pts;
        // AC-3: the packet takes the time of the frame that was just encoded, less the encoder's delay (measured with
        // `-debug_ts` on jumps between decoded frames: `encoder <- frame_pts:N`, `encoder -> pkt_pts:N-256`). AAC: the
        // packet of the frame before, dated by the encoder's frame queue.
        let output = match encoder {
            Encoder::Ac3(encoder) => {
                let bytes = encoder
                    .encode_frame(Samples::Float(&planes))
                    .map_err(|_| Error::Unsupported("the AC-3 encoder failed on a frame"))?;
                let padding = i64::try_from(encoder.initial_padding()).unwrap_or(0);
                let duration = i64::try_from(count).map_err(|_| Error::Unsupported("a frame that is too long"))?;
                Some((bytes, first.saturating_sub(padding), duration))
            }
            Encoder::Aac(encoder) => encoder
                .encode_at(Some((&planes, first)))
                .map_err(|_| Error::Unsupported("the AAC encoder failed on a frame"))?
                .map(|p: AacPacket| (p.data, p.pts, p.duration)),
        };
        for plane in &mut self.fifo {
            plane.drain(..count);
        }
        let step = i64::try_from(count).map_err(|_| Error::Unsupported("a frame that is too long"))?;
        // Take the samples off the decoded frames they came from.
        let mut left = step;
        while left > 0 {
            let Some(front) = self.chunks.front_mut() else {
                break;
            };
            let n = left.min(front.0);
            front.0 -= n;
            front.1 += n;
            left -= n;
            if front.0 == 0 {
                self.chunks.pop_front();
            }
        }
        self.fifo_pts = self.chunks.front().map_or(self.tail_pts, |c| c.1);
        match output {
            Some((bytes, time, duration)) => self.queue_packet(bytes, time, duration),
            None => Ok(()),
        }
    }

    /// Stores an encoded frame and queues its packet in decode-time order.
    fn queue_packet(&mut self, bytes: Vec<u8>, time: i64, duration: i64) -> Result<()> {
        if self.first_entry.is_none() {
            let (entry, _) = match self.params.codec {
                OutputCodec::Eac3 => eac3_entry(&[&bytes], None)?,
                _ => ac3_entry(&[&bytes])?,
            };
            self.first_entry = Some(entry);
        }
        let range = self.store.borrow_mut().push(bytes)?;
        let packet = Packet {
            stream: self.audio,
            dts: time,
            pts: Some(time),
            duration: u32::try_from(duration).map_err(|_| Error::Unsupported("a packet duration out of range"))?,
            keyframe: true,
            data: range,
        };
        self.insert_in_decode_order(packet);
        Ok(())
    }

    /// `mux.c:909–936` interleaves by decode time, with ties in output-stream order. A long source audio block can release
    /// several packets at once, including packets later than the next video packet the source will return.
    fn insert_in_decode_order(&mut self, packet: Packet) {
        let scale = i128::from(self.ticks_of(packet.stream).max(1));
        let track_order = |stream| self.ticks.iter().position(|&(track, _)| track == stream);
        let position = self.queue.partition_point(|other| {
            let left = i128::from(other.dts) * scale;
            let right = i128::from(packet.dts) * i128::from(self.ticks_of(other.stream).max(1));
            left.cmp(&right)
                .then_with(|| track_order(other.stream).cmp(&track_order(packet.stream)))
                .is_le()
        });
        self.queue.insert(position, packet);
    }

    /// The end of the input: the partial last frame.
    fn finish(&mut self) -> Result<()> {
        if let Some(resampler) = &mut self.resampler {
            let output = resampler.finish();
            let count = output.first().map_or(0, Vec::len);
            self.append_mixed(output, self.resample_end_pts, 0, count)?;
        }
        if self.fifo.first().is_some_and(|p| !p.is_empty()) {
            let count = self.fifo.first().map_or(0, Vec::len);
            self.encode(count)?;
        }
        // AAC: the frames the encoder still holds (`avcodec_send_frame(NULL)`).
        while let Some(Encoder::Aac(encoder)) = self.encoder.as_mut() {
            let Some(p) = encoder
                .encode_at(None)
                .map_err(|_| Error::Unsupported("the AAC encoder failed while draining"))?
            else {
                break;
            };
            self.queue_packet(p.data, p.pts, p.duration)?;
        }
        Ok(())
    }
}

impl PacketSource for Ac3TranscodeSource {
    fn next_packet(&mut self) -> Result<Option<Packet>> {
        loop {
            if let Some(head) = self.queue.front()
                && (self.inner_done
                    || self.micros(head.stream, head.dts) <= self.video_floor_us.min(self.audio_floor_us))
            {
                return Ok(self.queue.pop_front());
            }
            if self.inner_done {
                return Ok(None);
            }
            self.step()?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::ReaderSource;
    use std::io::Cursor;

    fn store(file: &[u8]) -> Store {
        Store {
            real: Box::new(ReaderSource::new(Cursor::new(file.to_vec())).expect("source")),
            frames: VecDeque::new(),
            next_offset: VIRTUAL_BASE,
            held: 0,
        }
    }

    struct Packets(VecDeque<Packet>);

    impl PacketSource for Packets {
        fn next_packet(&mut self) -> Result<Option<Packet>> {
            Ok(self.0.pop_front())
        }
    }

    #[test]
    fn ac3_init_requires_an_audio_packet_before_the_first_cut() {
        let fixture = include_bytes!("../../tests/fixtures/ac3/ac3_st_192k.ac3");
        let packet = |stream, dts, pts, size| Packet {
            stream,
            dts,
            pts: Some(pts),
            duration: 0,
            keyframe: true,
            data: ByteRange { offset: 0, size },
        };
        let start = packet(0, -80, 0, 0);
        let cut = packet(0, 2920, 3000, 0);
        let setup = |packets| {
            Ac3TranscodeSource::open(
                Box::new(Packets(packets)),
                1,
                store(fixture).real,
                vec![(0, 1000), (1, 48_000)],
                Ac3Params {
                    source: SourceCodec::Ac3,
                    codec: OutputCodec::Ac3,
                    channels: 2,
                    bit_rate: 192_000,
                    sample_rate: None,
                    volume: None,
                },
                None,
                SourceClock {
                    timing: SourceTiming::Samples,
                    raw: None,
                    pts_shift: 0,
                },
            )
            .expect("open transcode")
            .0
        };
        let video_time = Rational { num: 1, den: 1000 };
        let mut delayed = setup(VecDeque::from([start, cut, packet(1, 144_000, 144_000, 768)]));
        assert!(matches!(
            delayed.check_ac3_init(3_000_000, video_time),
            Err(Error::Unsupported(
                "an initial HLS fragment without AC-3 packets (REMUX-03)"
            ))
        ));

        let mut ready = setup(VecDeque::from([start, packet(1, 96_000, 96_000, 768), cut]));
        ready
            .check_ac3_init(3_000_000, video_time)
            .expect("first fragment has AC-3");
        assert_eq!(ready.next_packet().expect("first video"), Some(start));
        assert_eq!(ready.next_packet().expect("first audio").expect("packet").stream, 1);
        assert_eq!(ready.next_packet().expect("video keyframe"), Some(cut));
    }

    #[test]
    fn eac3_init_uses_only_the_frame_sizes_available_before_the_first_cut() {
        let fixture = include_bytes!("../../tests/fixtures/ac3/ac3_noise_st_44k.ac3");
        let first = crate::ac3_header::parse(fixture).expect("first frame");
        assert_eq!(first.sample_rate, 44_100);
        let packet = |dts| Packet {
            stream: 0,
            dts,
            pts: Some(dts),
            duration: 1536,
            keyframe: true,
            data: ByteRange {
                offset: 0,
                size: first.frame_size,
            },
        };
        for (hls_time_us, bit_rate) in [(20_000, 191_000), (6_000_000, 192_000)] {
            let (mut source, _) = Ac3TranscodeSource::open(
                Box::new(Packets([packet(0), packet(1536)].into())),
                0,
                store(fixture).real,
                vec![(0, 44_100)],
                Ac3Params {
                    source: SourceCodec::Ac3,
                    codec: OutputCodec::Eac3,
                    channels: 2,
                    bit_rate: 192_000,
                    sample_rate: None,
                    volume: None,
                },
                None,
                SourceClock {
                    timing: SourceTiming::Samples,
                    raw: None,
                    pts_shift: 0,
                },
            )
            .expect("open transcode");
            source.prepare_eac3_init(hls_time_us, None).expect("first fragment");
            let entry = source.sample_entry().expect("sample entry");
            assert_eq!(&entry[4..8], b"ec-3");
            assert_eq!(crate::fmp4::init::ac3_box_bit_rate(entry), Some(bit_rate));
            assert_eq!(source.next_packet().expect("first packet").expect("first").dts, -256);
            assert_eq!(source.next_packet().expect("second packet").expect("second").dts, 1280);
            assert!(source.next_packet().expect("end").is_none());
        }
    }

    #[test]
    fn read_serves_the_file_below_the_virtual_base_and_frames_above_it() {
        let mut s = store(b"0123456789");
        let a = s.push(vec![1, 2, 3]).expect("frame");
        let b = s.push(vec![4, 5]).expect("frame");
        assert_eq!(
            (a.offset, a.size, b.offset, b.size),
            (VIRTUAL_BASE, 3, VIRTUAL_BASE + 3, 2)
        );
        let mut file = [0u8; 4];
        s.read(3, &mut file).expect("file bytes");
        assert_eq!(&file, b"3456");
        let mut across = [0u8; 4];
        s.read(VIRTUAL_BASE + 1, &mut across).expect("two frames");
        assert_eq!(across, [2, 3, 4, 5]);
    }

    #[test]
    fn read_refuses_bytes_beyond_the_frames_and_frames_that_were_dropped() {
        let mut s = store(b"");
        s.push(vec![0; 8]).expect("frame");
        let mut buf = [0u8; 4];
        assert!(s.read(VIRTUAL_BASE + 6, &mut buf).is_err(), "past the last frame");
        assert!(s.read(VIRTUAL_BASE - 1 + (1 << 40), &mut buf).is_err(), "far above");
        // Older frames are dropped once the window is full; the newest always stays.
        let big = vec![0u8; WINDOW_BYTES / 2 + 1];
        s.push(big.clone()).expect("frame");
        s.push(big).expect("frame");
        assert!(s.read(VIRTUAL_BASE, &mut buf).is_err(), "the oldest frame is gone");
    }
}
