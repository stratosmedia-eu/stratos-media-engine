// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! **The probe contract (PROBE-01).** One entry point, [`probe`]: a [`ByteSource`] (a file through [`ReaderSource`],
//! bytes in memory through [`crate::source::SliceSource`], ABI-02's caller stream) in, a [`ProbeResult`] or an
//! [`Error`] out: [`Error::Malformed`] (offset + fixed reason) for a broken file, [`Error::Unsupported`] for a
//! container SME cannot probe yet, [`Error::Io`] when the source fails. The C ABI (`sme-ffi`), the `sme` program
//! (CLI-03) and the tests call only this; the container modules (`mp4`, later `matroska`) fill the model.
//!
//! The model holds what the ffprobe JSON subset Jellyfin reads carries (`corpus/golden/fixtures-probe/`,
//! the design notes), in exact form: times are tick counts in a time base ([`TimeValue`]),
//! never floating seconds, so ffprobe's text (`"0.200000"`, `"1/10240"`) is produced exactly and milliseconds are
//! derived for the C ABI and .NET. Codec names come from one table ([`CodecId`], `codec-ids.json`).

use crate::codec::CodecId;
use crate::malformed::{Error, Malformed, Result};
use crate::source::{ByteSource, ReaderSource};
use std::fmt;
use std::io::{Read, Seek};

/// A fraction such as a time base (`1/12800`) or a frame rate (`24000/1001`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Rational {
    /// Numerator.
    pub num: u64,
    /// Denominator (greater than zero in a valid probe result; the containers refuse a zero time scale).
    pub den: u64,
}

impl fmt::Display for Rational {
    /// ffprobe's text form, `num/den`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.num, self.den)
    }
}

/// A time or duration: `ticks` × `time_base` seconds, exact.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimeValue {
    /// Count of time-base units.
    pub ticks: u64,
    /// Seconds per tick.
    pub time_base: Rational,
}

impl TimeValue {
    /// `ticks` of `1/scale` seconds (a container time scale such as `mvhd`'s or `mdhd`'s).
    pub fn new(ticks: u64, scale: u32) -> Self {
        Self {
            ticks,
            time_base: Rational {
                num: 1,
                den: u64::from(scale),
            },
        }
    }

    /// The value in units of `1/per_second` seconds, rounded to the nearest (halves up, as ffprobe's `%f`);
    /// `None` for a zero denominator or when it does not fit a `u64`.
    pub fn in_units(self, per_second: u64) -> Option<u64> {
        let den = u128::from(self.time_base.den);
        if den == 0 {
            return None;
        }
        let scaled = u128::from(self.ticks)
            .checked_mul(u128::from(self.time_base.num))?
            .checked_mul(u128::from(per_second))?;
        u64::try_from(scaled.checked_add(den / 2)? / den).ok()
    }

    /// Milliseconds, rounded to the nearest (the C ABI's and the managed API's unit).
    pub fn millis(self) -> Option<u64> {
        self.in_units(1_000)
    }

    /// ffprobe's text: seconds with six decimals (`"0.200000"`). ffprobe multiplies the tick count by the time base as
    /// a double (`ts * av_q2d(tb)`) and prints it with `%f`, so a time exactly half a microsecond long rounds as the
    /// double's binary value does (`1105 / 14112000` is `0.069062`, not `0.069063`); the same arithmetic here
    ///.
    pub fn ffprobe_seconds(self) -> Option<String> {
        if self.time_base.den == 0 {
            return None;
        }
        let seconds = self.ticks as f64 * (self.time_base.num as f64 / self.time_base.den as f64);
        seconds.is_finite().then(|| format!("{seconds:.6}"))
    }
}

/// The container format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Container {
    /// ISO-BMFF: MP4, MOV, M4A, fragmented MP4 (PROBE-02).
    Mp4,
    /// Matroska and WebM (PROBE-03); the EBML DocType tells them apart.
    Matroska,
    /// A single-program MPEG transport stream.
    MpegTs {
        /// Transport stream identifier from the PAT.
        ts_id: u16,
        /// Raw transport packet size including any prefix.
        packet_size: u16,
    },
    /// MPEG program stream (TS-06).
    MpegPs,
    /// A concat demuxer script explicitly opened by the command.
    Concat,
    /// MPEG audio layer 3 with optional ID3 tags.
    Mp3,
    /// Native FLAC with Vorbis comments.
    Flac,
    /// Flash Video (FLV) with regular audio and video tags.
    Flv,
    /// Ogg with one Vorbis or Opus stream.
    Ogg,
    /// WavPack with an optional APEv2 tag.
    WavPack,
    /// RIFF/WAVE with uncompressed PCM.
    Wav,
    /// RIFF AVI with indexed media chunks.
    Avi,
    /// AIFF and AIFC with PCM.
    Aiff,
    /// Core Audio Format with PCM or ALAC.
    Caf,
    /// True Audio with an optional APEv2 tag.
    Tta,
    /// IVF with VP8, VP9 or AV1.
    Ivf,
    /// Sun AU with PCM.
    Au,
    /// Sony Wave64 with PCM.
    W64,
    /// SoX native with 32-bit PCM.
    Sox,
    /// Berkeley/IRCAM/CARL with PCM.
    Ircam,
    /// Simon & Schuster Interactive VAG with IMA ADPCM.
    Kvag,
    /// AST (Audio Stream) with 16-bit planar PCM.
    Ast,
    /// Ubisoft APM with IMA ADPCM.
    Apm,
    /// Westwood Studios AUD with IMA ADPCM.
    Wsaud,
    /// Creative Voice with PCM.
    Voc,
    /// CRI ADX with ADPCM.
    Adx,
    /// Raw AC-3 (TS-01, through the stream analysis core).
    Ac3,
    /// Raw E-AC-3 (TS-01).
    Eac3,
    /// Raw ADTS AAC (TS-02).
    Aac,
    /// Raw DTS (TS-02).
    Dts,
    /// LEGO Racers ALP with IMA ADPCM.
    Alp,
    /// Xilam DERF with DPCM.
    Derf,
    /// Konami PS2 SVAG with PSX ADPCM.
    Svag,
    /// Sierra SOL with PCM.
    Sol,
    /// NIST SPHERE with PCM, A-law or μ-law.
    Nist,
    /// Codec2 speech in a `.c2` file.
    Codec2,
    /// Yamaha SMAF with ADPCM.
    Mmf,
    /// CRYO APC with IMA ADPCM.
    Apc,
    /// Ensoniq Paris Audio File with PCM.
    Epaf,
    /// PVF (Portable Voice Format) with PCM.
    Pvf,
    /// Maxis XA with EA ADPCM.
    Xa,
    /// Sony PS3 MSF with PCM, ADPCM, ATRAC3 or MP3.
    Msf,
    /// GameCube RSD with PCM or ADPCM.
    Rsd,
    /// DSD Stream File.
    Dsf,
    /// Microsoft xWMA.
    XWma,
    /// QCP, the RIFF `QLCMfmt ` file.
    Qcp,
    /// NTT TwinVQ, the `TWIN` file (VQF).
    Vqf,
    /// Musepack, the `MP+` file (MPC).
    Mpc,
    /// Musepack SV8, the `MPCK` file.
    Mpc8,
    /// Monkey's Audio, the `MAC ` file (APE).
    Ape,
    /// TAK, the `tBaK` file.
    Tak,
}

impl Container {
    /// The `format_long_name` ffprobe prints.
    pub const fn ffprobe_format_long_name(self) -> &'static str {
        match self {
            Self::Mp4 => "QuickTime / MOV",
            Self::Matroska => "Matroska / WebM",
            Self::MpegPs => "MPEG-PS (MPEG-2 Program Stream)",
            Self::Concat => "Virtual concatenation script",
            Self::MpegTs { .. } => "MPEG-TS (MPEG-2 Transport Stream)",
            Self::Mp3 => "MP2/3 (MPEG audio layer 2/3)",
            Self::Flac => "raw FLAC",
            Self::Flv => "FLV (Flash Video)",
            Self::Ogg => "Ogg",
            Self::WavPack => "WavPack",
            Self::Wav => "WAV / WAVE (Waveform Audio)",
            Self::Avi => "AVI (Audio Video Interleaved)",
            Self::Aiff => "Audio IFF",
            Self::Caf => "Apple CAF (Core Audio Format)",
            Self::Tta => "TTA (True Audio)",
            Self::Ivf => "On2 IVF",
            Self::Au => "Sun AU",
            Self::W64 => "Sony Wave64",
            Self::Voc => "Creative Voice",
            Self::Alp => "LEGO Racers ALP",
            Self::Derf => "Xilam DERF",
            Self::Svag => "Konami PS2 SVAG",
            Self::Sol => "Sierra SOL",
            Self::Nist => "NIST SPeech HEader REsources",
            Self::Mmf => "Yamaha SMAF",
            Self::Apc => "CRYO APC",
            Self::Ast => "AST (Audio Stream)",
            Self::Apm => "Ubisoft Rayman 2 APM",
            Self::Wsaud => "Westwood Studios audio",
            Self::Sox => "SoX (Sound eXchange) native",
            Self::Ircam => "Berkeley/IRCAM/CARL Sound Format",
            Self::Kvag => "Simon & Schuster Interactive VAG",
            Self::Adx => "CRI ADX",
            Self::Ac3 => "raw AC-3",
            Self::Eac3 => "raw E-AC-3",
            Self::Aac => "raw ADTS AAC (Advanced Audio Coding)",
            Self::Dts => "raw DTS",
            Self::Codec2 => "codec2 .c2 demuxer",
            Self::Epaf => "Ensoniq Paris Audio File",
            Self::Pvf => "PVF (Portable Voice Format)",
            Self::Xa => "Maxis XA",
            Self::Msf => "Sony PS3 MSF",
            Self::Rsd => "GameCube RSD",
            Self::Dsf => "DSD Stream File (DSF)",
            Self::XWma => "Microsoft xWMA",
            Self::Qcp => "QCP",
            Self::Vqf => "Nippon Telegraph and Telephone Corporation (NTT) TwinVQ",
            Self::Mpc => "Musepack",
            Self::Mpc8 => "Musepack SV8",
            Self::Ape => "Monkey's Audio",
            Self::Tak => "raw TAK",
        }
    }

    /// Whether ffprobe prints a start time for this container (WAV sets none, so the stream and the format print no
    /// `start_pts` or `start_time`).
    pub const fn has_start_time(self) -> bool {
        !matches!(
            self,
            Self::Wav
                | Self::Aac
                | Self::W64
                | Self::Sox
                | Self::Ircam
                | Self::Wsaud
                | Self::Alp
                | Self::Codec2
                | Self::Mmf
                | Self::Apc
                | Self::Derf
                | Self::Svag
                | Self::Sol
                | Self::Nist
                | Self::Epaf
                | Self::Pvf
                | Self::Msf
                | Self::Rsd
                | Self::XWma
                | Self::Qcp
        )
    }

    /// The `format_name` ffprobe prints (one demuxer covers the whole family).
    pub const fn ffprobe_format_name(self) -> &'static str {
        match self {
            Self::Mp4 => "mov,mp4,m4a,3gp,3g2,mj2",
            Self::Matroska => "matroska,webm",
            Self::MpegPs => "mpeg",
            Self::Concat => "concat",
            Self::MpegTs { .. } => "mpegts",
            Self::Mp3 => "mp3",
            Self::Flac => "flac",
            Self::Flv => "flv",
            Self::Ogg => "ogg",
            Self::WavPack => "wv",
            Self::Wav => "wav",
            Self::Avi => "avi",
            Self::Aiff => "aiff",
            Self::Caf => "caf",
            Self::Tta => "tta",
            Self::Ivf => "ivf",
            Self::Au => "au",
            Self::W64 => "w64",
            Self::Voc => "voc",
            Self::Alp => "alp",
            Self::Derf => "derf",
            Self::Svag => "svag",
            Self::Sol => "sol",
            Self::Nist => "nistsphere",
            Self::Mmf => "mmf",
            Self::Apc => "apc",
            Self::Ast => "ast",
            Self::Apm => "apm",
            Self::Wsaud => "wsaud",
            Self::Sox => "sox",
            Self::Ircam => "ircam",
            Self::Kvag => "kvag",
            Self::Adx => "adx",
            Self::Ac3 => "ac3",
            Self::Eac3 => "eac3",
            Self::Aac => "aac",
            Self::Dts => "dts",
            Self::Codec2 => "codec2",
            Self::Epaf => "epaf",
            Self::Pvf => "pvf",
            Self::Xa => "xa",
            Self::Msf => "msf",
            Self::Rsd => "rsd",
            Self::Dsf => "dsf",
            Self::XWma => "xwma",
            Self::Qcp => "qcp",
            Self::Vqf => "vqf",
            Self::Mpc => "mpc",
            Self::Mpc8 => "mpc8",
            Self::Ape => "ape",
            Self::Tak => "tak",
        }
    }
}

/// The media type of a stream (ffprobe's `codec_type`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StreamKind {
    /// Video.
    Video,
    /// Audio.
    Audio,
    /// Subtitles.
    Subtitle,
    /// Attachments (fonts in Matroska).
    Attachment,
    /// Anything else (timecode, timed metadata).
    Data,
}

impl StreamKind {
    /// The name ffprobe uses (`video`, `audio`, `subtitle`, `attachment`, `data`).
    pub fn name(self) -> &'static str {
        match self {
            Self::Video => "video",
            Self::Audio => "audio",
            Self::Subtitle => "subtitle",
            Self::Attachment => "attachment",
            Self::Data => "data",
        }
    }
}

/// Disposition flags (ffprobe's `disposition`): the five Jellyfin reads and the ones the containers carry beside them
///. A flag the container cannot express is `false`, as ffprobe prints 0.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Disposition {
    /// The stream is the default of its kind.
    pub default: bool,
    /// A dubbed stream (Matroska `FlagOriginal` present and 0).
    pub dub: bool,
    /// The original-language stream (Matroska `FlagOriginal` 1).
    pub original: bool,
    /// A commentary stream (Matroska `FlagCommentary`).
    pub comment: bool,
    /// The stream must be shown (forced subtitles).
    pub forced: bool,
    /// For the hearing impaired (Matroska `FlagHearingImpaired`).
    pub hearing_impaired: bool,
    /// For the visually impaired (Matroska `FlagVisualImpaired`).
    pub visual_impaired: bool,
    /// A cover picture stored as a stream (MP4 `covr`, a Matroska image attachment); no container probe produces such
    /// a stream yet, so it is always `false` today.
    pub attached_pic: bool,
}

/// The remaining fields ffprobe prints for a stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamExtra {
    /// `codec_long_name`.
    pub codec_long_name: &'static str,
    /// `mime_codec_string` (`avc1.64000a`, `mp4a.40.2`).
    pub mime_codec_string: String,
    /// `coded_width` and `coded_height` (video).
    pub coded_size: Option<(u32, u32)>,
    /// `has_b_frames` (video).
    pub has_b_frames: Option<u32>,
    /// `chroma_location` (video).
    pub chroma_location: Option<&'static str>,
    /// `sample_fmt` (audio).
    pub sample_fmt: Option<&'static str>,
    /// `bits_per_sample` (audio).
    pub bits_per_sample: u32,
    /// `initial_padding` (audio).
    pub initial_padding: u32,
    /// `id` as the container numbers the stream (the MP4 track ID, printed in hex).
    pub id: Option<u32>,
    /// `start_pts` in the stream's time base.
    pub start_pts: u64,
    /// `duration_ts` in the stream's time base; `None` when ffprobe prints none (Matroska audio).
    pub duration_ts: Option<u64>,
    /// `extradata_size`: the length of the codec private data.
    pub extradata_size: usize,
    /// The `service_type` of the `Audio Service Type` side data ffprobe prints for AC-3 and E-AC-3 in MP4; `None` where
    /// it prints none.
    pub audio_service_type: Option<u32>,
}

/// Stream side data entry printed in `side_data_list`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SideData {
    /// Buffer properties from an MPEG-2 sequence header with VBR picture timing.
    CpbProperties {
        /// Peak bitrate in bits per second, or zero if unspecified.
        max_bit_rate: u64,
        /// Video buffering verifier capacity in bits.
        buffer_size: u64,
    },
    /// Mastering display metadata (`Mastering display metadata`).
    MasteringDisplay(MasteringDisplayMetadata),
    /// Mastering display metadata as exact fractions (Matroska `MasteringMetadata`, which FFmpeg turns into rationals with
    /// `av_d2q`, so the denominators differ per value); each group is present only when the source has it.
    MasteringDisplayRatios(crate::matroska::colour_hdr::MasteringDisplayMetadata),
    /// Content light level metadata (`Content light level metadata`).
    ContentLightLevel(ContentLightLevelMetadata),
    /// Dolby Vision configuration record (`DOVI configuration record`).
    DoviConfiguration(crate::dovi_config::DoviConfig),
    /// Frame cropping from an MP4/MOV `clap` box (`Frame Cropping`).
    FrameCropping(crate::mp4::clap::Crop),
}

/// Display primaries and luminance bounds of mastering display metadata.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MasteringDisplayMetadata {
    /// Display primaries in red, green, blue order: `[[x, y]; 3]`.
    pub primaries: [[u16; 2]; 3],
    /// White point coordinates: `[x, y]`.
    pub white_point: [u16; 2],
    /// Minimum display luminance.
    pub min_luminance: u32,
    /// Maximum display luminance.
    pub max_luminance: u32,
    /// Denominator for chromaticity coordinates.
    pub chroma_denominator: u32,
    /// Denominator for minimum luminance.
    pub min_luminance_denominator: u32,
    /// Denominator for maximum luminance.
    pub max_luminance_denominator: u32,
}

/// Content light level metadata.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContentLightLevelMetadata {
    /// Maximum content light level in cd/m² (`MaxCLL`).
    pub max_content: u64,
    /// Maximum frame-average light level in cd/m² (`MaxFALL`).
    pub max_average: u64,
}

/// One stream of a probed file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamInfo {
    /// Position of the stream in the file (track order, ffprobe's `index`).
    pub index: usize,
    /// Media type.
    pub kind: StreamKind,
    /// The codec.
    pub codec: CodecId,
    /// ffprobe's `profile` (`High`, `LC`), when read.
    pub profile: Option<String>,
    /// Picture width in pixels (video).
    pub width: Option<u32>,
    /// Picture height in pixels (video).
    pub height: Option<u32>,
    /// ffprobe's `pix_fmt` (`yuv420p`), when read (video).
    pub pix_fmt: Option<String>,
    /// Sample rate in Hz (audio).
    pub sample_rate: Option<u32>,
    /// Channel count (audio).
    pub channels: Option<u32>,
    /// Channel layout name when the count has a standard layout.
    pub channel_layout: Option<&'static str>,
    /// ffprobe's `level` (H.264 `level_idc`, HEVC `general_level_idc`, AV1 `seq_level_idx_0`), read from the codec
    /// configuration record; `None` where ffprobe takes it from the bitstream (VP9) or the record is absent.
    pub level: Option<i32>,
    /// H.264's `bits_per_raw_sample` (the luma bit depth), from the record; `None` for the other codecs, for which ffprobe
    /// prints none in the corpus.
    pub bits_per_raw_sample: Option<u32>,
    /// H.264 in a length-prefixed layout (`avcC`): the size of the NAL length prefix, which also means `is_avc` is true;
    /// `None` for other codecs and for Annex B streams.
    pub nal_length_size: Option<u32>,
    /// ffprobe's `codec_tag` as the little-endian number of the four characters the container gives (the MP4 sample entry
    /// type, `avc1` is `0x31637661`); 0 for Matroska, whose `CodecID` strings are not tags.
    pub codec_tag: u32,
    /// ffprobe's `r_frame_rate` (a lowest common frame rate) where the demuxer states it, `0/0` for streams that are not
    /// video; `None` for video where ffprobe would guess it from packet timestamps (see [`crate::frame_rate`]).
    pub r_frame_rate: Option<Rational>,
    /// ffprobe's `avg_frame_rate`, `0/0` for streams that are not video; `None` for video where the container states no
    /// rate.
    pub avg_frame_rate: Option<Rational>,
    /// Time base of the stream's timestamps.
    pub time_base: Rational,
    /// Stream duration, when the container states one.
    pub duration: Option<TimeValue>,
    /// The language tag ffprobe prints (ISO 639-2): `None` when it prints none. MP4 always has one (`mdhd`, `und`
    /// when unset); Matroska has one unless the track's language is `und` (FFmpeg drops that one).
    pub language: Option<String>,
    /// Disposition flags.
    pub disposition: Disposition,
    /// ffprobe's stream `bit_rate`, where the demuxer states one (MP4: the sample sizes over the media duration; a
    /// fragmented file: the sizes of all fragments); `None` where ffprobe prints none or the value is not computed
    ///.
    pub bit_rate: Option<u64>,
    /// ffprobe's `nb_frames` (the `stsz` sample count of a progressive MP4); `None` for Matroska and fragmented files.
    pub nb_frames: Option<u64>,
    /// The tags ffprobe prints besides the language, in its order (MP4: `creation_time`, `handler_name`, `vendor_id`,
    /// `encoder`, `name`; Matroska: `title`, `ENCODER`, `BPS`, `DURATION`, ...). The writer puts `creation_time`
    /// before the language and the others after it, as ffprobe does.
    pub tags: Vec<(String, String)>,
    /// `false` when the container has a tag box this reader does not handle: the tag list is then too short and the
    /// `sme` program leaves the file to the real ffprobe.
    pub tags_complete: bool,
    /// Side data entries printed for the stream in `side_data_list`.
    pub side_data: Vec<SideData>,
    /// The reader checked that ffprobe prints no unhandled `side_data_list` for the stream (no display matrix,
    /// unsupported Dolby Vision record, cropping, spherical or ambient viewing environment boxes); `false` when it did
    /// not check or found one.
    pub side_data_absent: bool,
    /// The fields beyond the ones above that `ffprobe` prints for every stream, when this reader can state all of them;
    /// `None` makes the `sme` program leave the file to ffprobe, which must print every field.
    pub ffprobe_extra: Option<StreamExtra>,
    /// ffprobe's `sample_aspect_ratio` (video; `None` where it prints none or [`video_signal_known`](Self::video_signal_known)
    /// is false).
    pub sample_aspect_ratio: Option<Rational>,
    /// ffprobe's `display_aspect_ratio`.
    pub display_aspect_ratio: Option<Rational>,
    /// ffprobe's `field_order` (`progressive`).
    pub field_order: Option<&'static str>,
    /// ffprobe's `color_range` (`tv`, `pc`).
    pub color_range: Option<&'static str>,
    /// ffprobe's `color_space`.
    pub color_space: Option<&'static str>,
    /// ffprobe's `color_transfer`.
    pub color_transfer: Option<&'static str>,
    /// ffprobe's `color_primaries`.
    pub color_primaries: Option<&'static str>,
    /// `true` when the seven fields above are exactly what ffprobe prints (always for streams that are not video; for H.264
    /// when its SPS was read and nothing it depends on is unknown); `false` makes the `sme` program leave the file to ffprobe
    ///.
    pub video_signal_known: bool,
    /// Codec configuration from the container (`avcC`, `esds`, `CodecPrivate`) as bytes for the muxer; empty when
    /// not read.
    pub codec_private: Vec<u8>,
}

/// ffprobe's text for a four-character code held as a little-endian number (`av_fourcc2str`): characters outside
/// `' '..='~'` as `[n]`.
pub fn fourcc_string(tag: u32) -> String {
    tag.to_le_bytes()
        .iter()
        .map(|&b| {
            if (b' '..=b'~').contains(&b) {
                char::from(b).to_string()
            } else {
                format!("[{b}]")
            }
        })
        .collect()
}

impl StreamInfo {
    /// Whether a missing [`bit_rate`](Self::bit_rate) means ffprobe prints none. It does for video, subtitles and the
    /// audio codecs the corpus shows without one (AAC, Opus, FLAC, Vorbis, ALAC); for the others ffprobe may work the rate
    /// out from the bitstream (AC-3, DTS, MP3) or the sample format (PCM), which the probe does not.
    pub fn bit_rate_unstated_is_exact(&self) -> bool {
        self.bit_rate.is_some()
            || self.kind != StreamKind::Audio
            || matches!(
                self.codec_name(),
                "aac"
                    | "opus"
                    | "flac"
                    | "vorbis"
                    | "speex"
                    | "alac"
                    | "truehd"
                    | "wavpack"
                    | "tta"
                    | "adpcm_psx"
                    | "adpcm_thp"
                    | "adpcm_thp_le"
                    | "adpcm_ima_rad"
                    | "atrac3"
                    | "musepack7"
                    | "musepack8"
                    | "ape"
                    | "tak"
                    | "qcelp"
                    | "evrc"
                    | "smv"
                    | "4gv"
            )
    }

    /// ffprobe's `codec_tag_string`: the four characters of the tag, a character outside `' '..='~'` written as `[n]`
    /// (`avc1`, `[0][0][0][0]`).
    pub fn codec_tag_string(&self) -> String {
        fourcc_string(self.codec_tag)
    }

    /// ffprobe's `codec_name`.
    pub fn codec_name(&self) -> &'static str {
        self.codec.ffprobe_name()
    }

    /// The duration in milliseconds (rounded to the nearest), when known.
    pub fn duration_ms(&self) -> Option<u64> {
        self.duration.and_then(TimeValue::millis)
    }
}

/// Container-level facts of a probed file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormatInfo {
    /// The container.
    pub container: Container,
    /// Duration of the whole file, when known (in the container's own time base; ffprobe prints it in microseconds).
    pub duration: Option<TimeValue>,
    /// Average bits per second over the whole file, when the duration is known and not zero.
    pub bit_rate: Option<u64>,
    /// ffprobe's `probe_score` (100 for a file the demuxer recognises by its signature), when stated.
    pub probe_score: Option<u32>,
    /// ffprobe's `start_time` of the file: the lowest start of its streams, when this reader can tell it. `None`
    /// where it depends on packet timestamps the probe does not read.
    pub start_time: Option<TimeValue>,
    /// The file's tags in ffprobe's order (MP4: `major_brand`, `minor_version`, `compatible_brands`, `creation_time`,
    /// then the `udta`/`ilst` items in file order; Matroska: `Info` and `Tags` items).
    pub tags: Vec<(String, String)>,
    /// `false` when the container has a tag box this reader does not handle (see [`StreamInfo::tags_complete`]).
    pub tags_complete: bool,
    /// `true` when `streams` holds every stream ffprobe lists for the file's attachments: the file has none, or they
    /// are modelled (Matroska attachment streams). `false` for an MP4 `covr` cover picture and for a Matroska
    /// attachment the reader cannot reproduce (a picture, an incomplete entry); the `sme` program then leaves the file
    /// to the real ffprobe.
    pub attachments_complete: bool,
}

impl FormatInfo {
    /// The FFmpeg format name list (`mov,mp4,m4a,3gp,3g2,mj2`, `matroska,webm`).
    pub fn format_name(&self) -> &'static str {
        self.container.ffprobe_format_name()
    }

    /// The duration in milliseconds (rounded to the nearest), when known.
    pub fn duration_ms(&self) -> Option<u64> {
        self.duration.and_then(TimeValue::millis)
    }
}

/// One chapter as ffprobe lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chapter {
    /// ffprobe's chapter `id` (Matroska: the `ChapterUID`; MP4: the position).
    pub id: i64,
    /// The unit of `start` and `end` (`1/1000000000` for Matroska, `1/10000000` for `chpl`).
    pub time_base: Rational,
    /// Start in `time_base` ticks.
    pub start: u64,
    /// End in `time_base` ticks, when the container states one.
    pub end: Option<u64>,
    /// The chapter's tags in ffprobe's order (`title` first).
    pub tags: Vec<(String, String)>,
}

impl Chapter {
    /// ffprobe's `compute_chapters_end` (libavformat/demux.c) for the chapters that state no end: the start of the next
    /// chapter in start order, or the end of the file (its duration after its start time) for the last, never before the
    /// chapter's own start. Needs the file's duration; with a missing end and an unknown `start_time` it returns `false`
    /// and leaves the ends as they are. It also returns `false`, changing nothing, when a time base is so large that the
    /// arithmetic would leave `u128` (FFmpeg's time bases are 32-bit, so ffprobe has no answer there).
    pub fn fill_ends(chapters: &mut [Chapter], duration: Option<TimeValue>, start_time: Option<TimeValue>) -> bool {
        if chapters.iter().all(|c| c.end.is_some()) {
            return true;
        }
        let Some(ends) = Self::computed_ends(chapters, duration, start_time) else {
            return false;
        };
        for (chapter, end) in chapters.iter_mut().zip(ends) {
            if chapter.end.is_none() {
                chapter.end = end;
            }
        }
        true
    }

    /// The ends [`Chapter::fill_ends`] gives each chapter (`None` for a chapter whose end is past `u64`), or `None` for
    /// an unknown start time or an overflow.
    fn computed_ends(
        chapters: &[Chapter],
        duration: Option<TimeValue>,
        start_time: Option<TimeValue>,
    ) -> Option<Vec<Option<u64>>> {
        // The file's end in microseconds: its duration after its start time (a start time of 0 when none is stated).
        // `Some(None)`: a zero denominator, so no value.
        let micros = |t: TimeValue| -> Option<Option<u128>> {
            let den = u128::from(t.time_base.den);
            if den == 0 {
                return Some(None);
            }
            let scaled = u128::from(t.ticks)
                .checked_mul(1_000_000)?
                .checked_mul(u128::from(t.time_base.num))?
                .checked_add(den / 2)?;
            Some(Some(scaled / den))
        };
        let max_time = match duration.map(micros) {
            None | Some(Some(None)) => 0,
            Some(None) => return None,
            Some(Some(Some(d))) => d.checked_add(start_time.map(micros)???)?,
        };
        // Start order across time bases, ties by id: `start·num / den` compared as `start·num · den'`, which fits when
        // every `start·num` times the largest `den` does.
        let keys: Vec<(u128, u128, i64)> = chapters
            .iter()
            .map(|c| {
                Some((
                    u128::from(c.start).checked_mul(u128::from(c.time_base.num))?,
                    u128::from(c.time_base.den),
                    c.id,
                ))
            })
            .collect::<Option<_>>()?;
        let largest_den = keys.iter().map(|k| k.1).max().unwrap_or(1);
        if keys.iter().any(|k| k.0.checked_mul(largest_den).is_none()) {
            return None;
        }
        let mut order: Vec<usize> = (0..chapters.len()).collect();
        order.sort_by(|&a, &b| match (keys.get(a), keys.get(b)) {
            (Some((na, da, ia)), Some((nb, db, ib))) => (na * db).cmp(&(nb * da)).then(ia.cmp(ib)),
            _ => std::cmp::Ordering::Equal,
        });
        let mut ends: Vec<Option<u64>> = chapters.iter().map(|c| c.end).collect();
        for (position, &index) in order.iter().enumerate() {
            let next = order
                .get(position + 1)
                .and_then(|&n| chapters.get(n))
                .map(|c| (c.start, c.time_base));
            let Some(chapter) = chapters.get(index) else {
                continue;
            };
            if chapter.end.is_some() {
                continue;
            }
            let (num, den) = (u128::from(chapter.time_base.num), u128::from(chapter.time_base.den));
            let mut end = match max_time != 0 && num != 0 {
                true => Some(
                    max_time.checked_mul(den)?.checked_add(num.checked_mul(500_000)?)? / num.checked_mul(1_000_000)?,
                ),
                false => None,
            };
            if let Some((start, base)) = next {
                // The next start in this chapter's time base (`av_rescale_q`).
                if base.den != 0 && num != 0 {
                    let divisor = u128::from(base.den).checked_mul(num)?;
                    let next_start = u128::from(start)
                        .checked_mul(u128::from(base.num))?
                        .checked_mul(den)?
                        .checked_add(divisor / 2)?
                        / divisor;
                    if next_start > u128::from(chapter.start) && end.is_none_or(|e| next_start < e) {
                        end = Some(next_start);
                    }
                }
            }
            let end = end
                .filter(|&e| e >= u128::from(chapter.start))
                .unwrap_or(u128::from(chapter.start));
            if let Some(slot) = ends.get_mut(index) {
                *slot = u64::try_from(end).ok();
            }
        }
        Some(ends)
    }
}

/// How far ffprobe's stream analysis (`avformat_find_stream_info`) has to read for a probe result to be ffprobe's
/// it reads packets until its limits, `-probesize` bytes and the analysis duration, and some fields depend
/// on whether a packet came before them (the start and duration of an H.264 stream in Matroska). The answer holds only
/// when the command's limits are above these values; the `sme` program checks that with a margin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AnalysisNeeded {
    /// Bytes of packets read before the last packet the answer depends on.
    pub bytes: u64,
    /// Microseconds of packets analysed up to that packet, at most.
    pub micros: u64,
}

impl AnalysisNeeded {
    /// The larger of both values: what two answers together need.
    pub fn union(self, other: Self) -> Self {
        Self {
            bytes: self.bytes.max(other.bytes),
            micros: self.micros.max(other.micros),
        }
    }
}

/// The result of probing a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeResult {
    /// Container facts.
    pub format: FormatInfo,
    /// Streams in file order.
    pub streams: Vec<StreamInfo>,
    /// Chapters in ffprobe's order.
    pub chapters: Vec<Chapter>,
    /// `false` when the container has chapters this reader does not list (an MP4 chapter track, a chapter without an
    /// end): the list is then not what ffprobe prints and the `sme` program leaves the file to the real ffprobe.
    pub chapters_complete: bool,
    /// How far ffprobe has to read for this result to be its answer; `None` when no field depends on it.
    pub analysis_needed: Option<AnalysisNeeded>,
}

/// The bytes a probe keeps from the file after it returns (codec private data of every stream), checked against
/// [`crate::limits::MAX_PROBE_MEMORY_PER_FILE`] as they are added (128 tracks of 64 MB each).
#[derive(Debug, Default)]
pub(crate) struct RetainedBytes(u64);

impl RetainedBytes {
    /// Counts `len` more bytes kept for the element at `offset`.
    pub(crate) fn add(&mut self, len: usize, offset: u64) -> std::result::Result<(), Malformed> {
        let total = u64::try_from(len)
            .ok()
            .and_then(|len| self.0.checked_add(len))
            .filter(|&total| total <= crate::limits::MAX_PROBE_MEMORY_PER_FILE)
            .ok_or(Malformed::new(offset, "codec private data above the memory limit"))?;
        self.0 = total;
        Ok(())
    }
}

/// Bytes [`detect`] reads: the 4-byte EBML ID, or a box size and type at offset 4, with room for a check of more.
const DETECT_BYTES: usize = 12;

/// Probes the file: names the container from its first bytes, then lets that container's probe read it.
///
/// # Errors
///
/// [`Error::Malformed`] for a file that breaks its format or a limit, [`Error::Unsupported`] for a container SME does
/// not probe (yet), [`Error::Io`] when the source fails.
pub fn probe(source: &mut dyn ByteSource) -> Result<ProbeResult> {
    probe_with_budget(source, crate::analysis::limits::Budget::default())
}

/// Probes a byte source using the requested limits for packet-driven stream analysis.
///
/// # Errors
///
/// As [`probe`]. A packet analysis beyond the reader's supported bounds is unsupported.
pub fn probe_with_budget(source: &mut dyn ByteSource, budget: crate::analysis::limits::Budget) -> Result<ProbeResult> {
    match detect(source)? {
        Container::Mp4 => crate::mp4::probe::probe(source),
        Container::Matroska => crate::matroska::probe::probe(source),
        Container::MpegTs { .. } => crate::ts_probe::probe(source, budget),
        Container::MpegPs => crate::ps_probe::probe(source, budget),
        Container::Concat => Err(Error::Unsupported("concat requires an explicitly named script")),
        Container::Mp3 => crate::mp3::probe(source),
        Container::Flac => crate::flac_probe::probe(source),
        Container::Flv => crate::flv_probe::probe(source, budget),
        Container::Ogg => crate::ogg_probe::probe(source),
        Container::WavPack => crate::wavpack_probe::probe(source),
        Container::Wav => crate::wav_probe::probe(source),
        Container::Avi => crate::avi_probe::probe(source),
        Container::Aiff => crate::aiff_probe::probe(source),
        Container::Caf => crate::caf_probe::probe(source),
        Container::Tta => crate::tta_probe::probe(source),
        Container::Ivf => crate::ivf_probe::probe(source),
        Container::Au => crate::au_probe::probe(source),
        Container::W64 => crate::w64_probe::probe(source),
        Container::Voc => crate::voc_probe::probe(source),
        Container::Alp => crate::alp_probe::probe(source),
        Container::Derf => crate::derf_probe::probe(source),
        Container::Svag => crate::svag_probe::probe(source),
        Container::Sol => crate::sol_probe::probe(source),
        Container::Nist => crate::nist_probe::probe(source),
        Container::Pvf => crate::pvf_probe::probe(source),
        Container::Xa => crate::xa_probe::probe(source),
        Container::Rsd => crate::rsd_probe::probe(source),
        Container::Mmf => crate::mmf_probe::probe(source),
        Container::Apc => crate::apc_probe::probe(source),
        Container::Ast => crate::ast_probe::probe(source),
        Container::Apm => crate::apm_probe::probe(source),
        Container::Wsaud => crate::wsaud_probe::probe(source),
        Container::Sox => crate::sox_probe::probe(source),
        Container::Ircam => crate::ircam_probe::probe(source),
        Container::Kvag => crate::kvag_probe::probe(source),
        Container::Adx => crate::adx_probe::probe(source),
        Container::Ac3 | Container::Eac3 => crate::ac3_raw_probe::probe(source),
        Container::Aac => crate::adts_probe::probe(source),
        Container::Dts => crate::dts_probe::probe(source),
        Container::Codec2 => crate::codec2_probe::probe(source),
        Container::Epaf => crate::epaf_probe::probe(source),
        Container::Msf => crate::msf_probe::probe(source),
        Container::Dsf => crate::dsf_probe::probe(source),
        Container::XWma => crate::xwma_probe::probe(source),
        Container::Qcp => crate::qcp_probe::probe(source),
        Container::Vqf => crate::vqf_probe::probe(source),
        Container::Mpc => crate::mpc_probe::probe(source),
        Container::Mpc8 => crate::mpc8_probe::probe(source),
        Container::Ape => crate::ape_probe::probe(source),
        Container::Tak => crate::tak_probe::probe(source),
    }
}

/// [`probe`] over any `Read + Seek` (a file): wraps it in a [`ReaderSource`].
///
/// # Errors
///
/// As [`probe`]; learning the length is an [`Error::Io`].
pub fn probe_reader<R: Read + Seek>(reader: R) -> Result<ProbeResult> {
    probe(&mut ReaderSource::new(reader)?)
}

/// Probes a reader with the given limits for packet-driven stream analysis.
///
/// # Errors
///
/// As [`probe_reader`]. A packet analysis that exceeds the reader's bounded work is unsupported.
pub fn probe_reader_with_budget<R: Read + Seek>(
    reader: R,
    budget: crate::analysis::limits::Budget,
) -> Result<ProbeResult> {
    probe_with_budget(&mut ReaderSource::new(reader)?, budget)
}

/// Names the container from the first bytes of the file.
///
/// # Errors
///
/// [`Error::Malformed`] for a file too short to name, [`Error::Unsupported`] for bytes of no container SME knows.
pub fn detect(source: &mut dyn ByteSource) -> Result<Container> {
    let mut head = [0u8; DETECT_BYTES];
    let filled = usize::try_from(source.len()).map_or(DETECT_BYTES, |len| len.min(DETECT_BYTES));
    let head = head.get_mut(..filled).unwrap_or_default();
    source.read_exact_at(0, head)?;
    if head.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        return Ok(Container::Matroska);
    }
    // The ADTS sync has the MPEG sync prefix but its layer bits are zero.
    if crate::adts_probe::has_sync(head) {
        return Ok(Container::Aac);
    }
    // MPEG audio: ID3v2 tags, or a frame sync (11 set bits).
    if head.starts_with(b"ID3") || matches!(head, [0xFF, second, ..] if *second & 0xE0 == 0xE0) {
        return Ok(Container::Mp3);
    }
    if head.starts_with(b"FLV\x01") && source.len() >= crate::flv_probe::MIN_FILE_BYTES {
        return Ok(Container::Flv);
    }
    if head.starts_with(b"fLaC") {
        return Ok(Container::Flac);
    }
    if head.starts_with(b"OggS") {
        return Ok(Container::Ogg);
    }
    if head.starts_with(b"caff") {
        return Ok(Container::Caf);
    }
    if head.starts_with(b"DKIF") {
        return Ok(Container::Ivf);
    }
    // IRCAM: the magic 0x64A3 with a 0x0100 to 0x0400 word, in either byte order (`ircam_header::probe_score`).
    if (head.starts_with(&[0x64, 0xA3]) && head.get(3) == Some(&0) && matches!(head.get(2), Some(1..=4)))
        || (head.get(3) == Some(&0x64)
            && head.get(2) == Some(&0xA3)
            && head.first() == Some(&0)
            && matches!(head.get(1), Some(1..=3)))
    {
        return Ok(Container::Ircam);
    }
    // LEGO Racers ALP: the magic `ALP ` (`alp_header::probe_score` checks the header; a file without ADPCM falls back).
    if head.starts_with(b"ALP ") {
        return Ok(Container::Alp);
    }
    // KVAG: the magic (`kvag_header::MAGIC`).
    if head.starts_with(crate::kvag_header::MAGIC) {
        return Ok(Container::Kvag);
    }
    // AST: the `STRM` magic (`ast_header::probe_score` checks it again).
    if head.starts_with(b"STRM") {
        return Ok(Container::Ast);
    }
    // The Wave64 `riff` GUID (its first eight bytes; `w64_header::GUID_RIFF`).
    if head.starts_with(b"riff\x2E\x91\xCF\x11") {
        return Ok(Container::W64);
    }
    // SoX native: the magic in either byte order (`.SoX` little-endian, `XoS.` big-endian).
    if head.starts_with(b".SoX") || head.starts_with(b"XoS.") {
        return Ok(Container::Sox);
    }
    if head.starts_with(b"TTA1") {
        return Ok(Container::Tta);
    }
    if head.starts_with(b".snd") {
        return Ok(Container::Au);
    }
    if head.starts_with(b"wvpk") {
        return Ok(Container::WavPack);
    }
    if let [b'R', b'I', b'F', b'F', a, b, c, d, b'A', b'V', b'I', b' '] = head
        && u32::from_le_bytes([*a, *b, *c, *d]) >= 4
    {
        return Ok(Container::Avi);
    }
    if head.starts_with(b"RIFF") && head.get(8..12) == Some(b"WAVE".as_slice()) {
        return Ok(Container::Wav);
    }
    if head.starts_with(b"FORM") && matches!(head.get(8..12), Some(b"AIFF" | b"AIFC")) {
        return Ok(Container::Aiff);
    }
    // Creative Voice: the magic `Creative Voice File` (`voc_header::probe_score` checks the rest).
    if source.len() >= 20 {
        let mut magic = [0u8; 20];
        source.read_exact_at(0, &mut magic)?;
        if magic.starts_with(b"Creative Voice File") {
            return Ok(Container::Voc);
        }
    }
    if head.len() < 8 {
        return Err(Malformed::new(0, "file too short to name a container").into());
    }
    // Westwood AUD has no signature at 0: the chunk signature at 16 and the header fields decide
    // (`wsaud_header::probe_score`, FFmpeg's score 50); checked only after the MP4 box types below.
    let wsaud = source.len() >= 20 && {
        let mut prefix = [0u8; 20];
        source.read_exact_at(0, &mut prefix)?;
        crate::wsaud_header::probe_score(&prefix) == crate::wsaud_header::PROBE_SCORE
    };
    // CRI ADX: the magic 0x8000 and the copyright string at the header offset (`adx_probe`); checked after the MP4 box
    // types, APM and Westwood AUD, and only for the two magic bytes.
    let adx = head.starts_with(&[0x80, 0x00]) && crate::adx_probe::is_adx(source)?;
    // Xilam DERF: the magic `DERF` and a channel count of 1 or 2 (`derf_header::probe_score`), checked after the other magics.
    let derf = crate::derf_header::probe_score(head) != 0;
    // Konami PS2 SVAG: the magic `Svag` at 0 (`svag_header::probe_score`, FFmpeg's score 100), checked after the other magics.
    let svag = crate::svag_header::probe_score(head) != 0;
    // Sierra SOL: the magic 0x0B8D, 0x0C0D or 0x0C8D and `SOL\0` at 2 (`sol_header::probe_score`), checked after the other magics.
    let sol = crate::sol_header::probe_score(head) != 0;
    // NIST SPHERE: the magic `NIST_1A` and a newline at 0 (`nist_header::probe_score`, FFmpeg's score 100), checked after the
    // other magics.
    let nist = crate::nist_header::probe_score(head) != 0;
    // PVF: the magic `PVF1\n` at 0 (`pvf_header::probe_score`, FFmpeg's score 100), checked after the other magics.
    let pvf = crate::pvf_header::probe_score(head) != 0;
    // Codec2: the magic C0 DE C2 and the version bytes (`codec2_probe`, FFmpeg's score 51); checked after the other magics.
    let codec2 = crate::codec2_header::probe_score(head) == crate::codec2_header::PROBE_SCORE;
    // Yamaha SMAF: `MMMD` and `CNTI` at 8 (`mmf_header::probe_score`, FFmpeg's score 100), checked after the other magics.
    let mmf = source.len() >= 12 && {
        let mut prefix = [0u8; 12];
        source.read_exact_at(0, &mut prefix)?;
        crate::mmf_header::probe_score(&prefix) != 0
    };
    // CRYO APC: the magic `CRYO_APC` at 0 (`apc_header::probe_score`, FFmpeg's score 100), checked after the other magics.
    let apc = crate::apc_header::probe_score(head) != 0;
    // Ensoniq Paris EPAF: tag `fap ` or ` paf`, word at 4 zero, rate and channels words at 12 and 20 non-zero
    // (`epaf_header::probe_score`, FFmpeg's score 75), checked after the other magics.
    let epaf = source.len() >= 24 && {
        let mut prefix = [0u8; 24];
        source.read_exact_at(0, &mut prefix)?;
        crate::epaf_header::probe_score(&prefix) != 0
    };
    // Maxis XA: tag `XA\0\0`, `XAI\0` or `XAJ\0` at 0 (`xa_header::parse` checks the rest).
    let xa = matches!(head.get(..4), Some(b"XA\0\0" | b"XAI\0" | b"XAJ\0"));
    // GameCube RSD: `RSD` and version 2..=6 at 0 (`rsd_header::probe_score`), checked after the other magics.
    let rsd = source.len() >= 20 && {
        let mut prefix = [0u8; 20];
        source.read_exact_at(0, &mut prefix)?;
        crate::rsd_header::probe_score(&prefix) > 0
    };
    // DSD Stream File: magic `DSD ` and chunk size 28 at offset 4 (`dsf_header::probe`, FFmpeg's score 100).
    let dsf = crate::dsf_header::probe(head);
    // Microsoft xWMA: `RIFF` and `XWMA` at 8 (`xwma_header::probe_score`, FFmpeg's score 100), checked after the other magics.
    let xwma = crate::xwma_header::probe_score(head) != 0;
    // QCP: `RIFF` and `QLCMfmt ` at 8 (`qcp_header::probe_score`, FFmpeg's score 100), checked after the other magics. The
    // magic ends past the 12 bytes of `head`, so it is read here.
    let qcp = source.len() >= 16 && {
        let mut prefix = [0u8; 16];
        source.read_exact_at(0, &mut prefix)?;
        crate::qcp_header::probe_score(&prefix) != 0
    };
    // NTT TwinVQ: the tag `TWIN` at 0 (`vqf_header::probe_score`, FFmpeg's 100 or 50), read past the 12-byte head.
    // Musepack SV7: `MP+` and the version byte 0x07 or 0x17 at 0 (`mpc_header::probe`, FFmpeg's score 100).
    let mpc = crate::mpc_header::probe(head);
    // Musepack SV8: `MPCK` at 0 and a complete `SH` packet near the start (`mpc8_header::probe`, FFmpeg's score 100), read
    // past the 12-byte head.
    // Monkey's Audio: `MAC ` at 0 (`ape_header` checks the version and the rest), read from the 12-byte head.
    let ape = head.starts_with(b"MAC ");
    // TAK: the tag `tBaK` at 0 (`tak_header::probe_score`, FFmpeg's score 50), checked after the other magics.
    let tak = crate::tak_header::probe_score(head) != 0;
    let mpc8 = source.len() >= 16 && {
        let mut prefix = vec![0u8; usize::try_from(source.len().min(4096)).unwrap_or(0)];
        source.read_exact_at(0, &mut prefix)?;
        crate::mpc8_header::probe(&prefix)
    };
    // Raw AC-3/E-AC-3: seven CRC-checked frames in a row from offset 0 (`ac3_raw_probe::is_raw_ac3`, FFmpeg's score 51);
    // after the MP4 box types, since an MP4 whose first box is about 192 MiB long starts with the same two bytes.
    let ac3 = head.starts_with(&[0x0B, 0x77]) && crate::ac3_raw_probe::is_raw_ac3(source)?;
    let vqf = source.len() >= 16 && {
        let mut prefix = [0u8; 16];
        source.read_exact_at(0, &mut prefix)?;
        crate::vqf_header::probe_score(&prefix) != 0
    };
    match head.get(4..8) {
        Some(b"ftyp" | b"moov" | b"styp" | b"free" | b"skip" | b"wide" | b"mdat") => Ok(Container::Mp4),
        // APM: the format tag 0x2000 (little-endian), only after the MP4 box types: an MP4 whose first box is 2 to 4 MiB
        // long starts with the same two bytes. `apm_header::probe_score` checks the rest of the header.
        _ if head.starts_with(&[0x00, 0x20]) => Ok(Container::Apm),
        // Westwood AUD after APM: FFmpeg scores APM 99 and AUD 50, and an APM rate field can pass the AUD check.
        _ if wsaud => Ok(Container::Wsaud),
        _ if adx => Ok(Container::Adx),
        _ if derf => Ok(Container::Derf),
        _ if svag => Ok(Container::Svag),
        _ if sol => Ok(Container::Sol),
        _ if nist => Ok(Container::Nist),
        _ if pvf => Ok(Container::Pvf),
        _ if codec2 => Ok(Container::Codec2),
        _ if mmf => Ok(Container::Mmf),
        _ if apc => Ok(Container::Apc),
        _ if epaf => Ok(Container::Epaf),
        _ if xa => Ok(Container::Xa),
        _ if head.starts_with(crate::msf_header::MAGIC) => Ok(Container::Msf),
        _ if rsd => Ok(Container::Rsd),
        _ if dsf => Ok(Container::Dsf),
        _ if xwma => Ok(Container::XWma),
        _ if qcp => Ok(Container::Qcp),
        _ if vqf => Ok(Container::Vqf),
        _ if mpc => Ok(Container::Mpc),
        _ if mpc8 => Ok(Container::Mpc8),
        _ if ape => Ok(Container::Ape),
        _ if tak => Ok(Container::Tak),
        _ if crate::ps_probe::has_pack(head) => Ok(Container::MpegPs),
        // The probe names `ac3` or `eac3` from the frames it reads.
        _ if ac3 => Ok(Container::Ac3),
        _ if crate::dts_probe::has_sync(head) => Ok(Container::Dts),
        _ => {
            crate::ts_probe::detect(source)?.ok_or(Error::Unsupported("container not recognised from its first bytes"))
        }
    }
}

/// A bounds-checked big-endian cursor over a loaded payload; every read says whether it fitted.
#[derive(Debug, Clone, Copy)]
pub struct Payload<'a> {
    data: &'a [u8],
    position: usize,
}

impl<'a> Payload<'a> {
    /// Creates a cursor at the start of `data`.
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, position: 0 }
    }

    /// Bytes left.
    pub fn remaining(&self) -> usize {
        self.data.len() - self.position
    }

    /// Skips `count` bytes; `None` (and no move) when fewer remain.
    pub fn skip(&mut self, count: usize) -> Option<()> {
        (count <= self.remaining()).then(|| self.position += count)
    }

    fn take<const N: usize>(&mut self) -> Option<[u8; N]> {
        let bytes: [u8; N] = self
            .data
            .get(self.position..self.position.checked_add(N)?)?
            .try_into()
            .ok()?;
        self.position += N;
        Some(bytes)
    }

    /// The next `count` bytes; `None` (and no move) when fewer remain.
    pub fn bytes(&mut self, count: usize) -> Option<&'a [u8]> {
        let data = self.data.get(self.position..self.position.checked_add(count)?)?;
        self.position += count;
        Some(data)
    }

    /// Reads one byte.
    pub fn u8(&mut self) -> Option<u8> {
        self.take::<1>().map(|b| b[0])
    }

    /// Reads a big-endian 16-bit value.
    pub fn u16(&mut self) -> Option<u16> {
        self.take().map(u16::from_be_bytes)
    }

    /// Reads a big-endian 32-bit value.
    pub fn u32(&mut self) -> Option<u32> {
        self.take().map(u32::from_be_bytes)
    }

    /// Reads a big-endian 64-bit value.
    pub fn u64(&mut self) -> Option<u64> {
        self.take().map(u64::from_be_bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::SliceSource;

    #[test]
    fn payload_reads_big_endian_and_refuses_short_data_without_moving() {
        let mut p = Payload::new(&[0, 1, 0, 0, 0, 2, 9]);
        assert_eq!(p.u16(), Some(1));
        assert_eq!(p.u32(), Some(2));
        assert_eq!(p.u32(), None);
        assert_eq!(p.remaining(), 1);
        assert_eq!(p.u8(), Some(9));
        assert_eq!(p.u8(), None);
        assert_eq!(p.skip(1), None);
        assert_eq!(Payload::new(&[0; 8]).u64(), Some(0));
    }

    #[test]
    fn rational_displays_as_a_fraction() {
        assert_eq!(Rational { num: 1, den: 12800 }.to_string(), "1/12800");
        assert_eq!(StreamKind::Data.name(), "data");
        assert_eq!(StreamKind::Attachment.name(), "attachment");
    }

    #[test]
    fn time_value_rounds_to_the_nearest_unit_and_refuses_overflow() {
        let base = TimeValue::new(2048, 10240);
        assert_eq!(base.millis(), Some(200));
        assert_eq!(base.ffprobe_seconds().as_deref(), Some("0.200000"));
        let ntsc = TimeValue::new(1001, 30000);
        assert_eq!(ntsc.ffprobe_seconds().as_deref(), Some("0.033367"));
        assert_eq!(ntsc.millis(), Some(33));
        assert_eq!(TimeValue::new(1, 0).millis(), None);
        let huge = TimeValue {
            ticks: u64::MAX,
            time_base: Rational { num: u64::MAX, den: 1 },
        };
        assert_eq!(huge.millis(), None);
    }

    #[test]
    fn detect_names_mp4_and_matroska_and_refuses_the_rest() {
        let named = |bytes: &[u8]| detect(&mut SliceSource::new(bytes));
        assert_eq!(named(b"\0\0\0\x14ftypisom").ok(), Some(Container::Mp4));
        assert_eq!(named(b"\x1A\x45\xDF\xA3").ok(), Some(Container::Matroska));
        assert!(matches!(named(b"\x47\x40\x00\x10\0\0\0\0"), Err(Error::Unsupported(_))));
        assert!(matches!(named(b"RIFF\0\0\0\0AVI "), Err(Error::Unsupported(_))));
        // An `mdat` of 0x0020_0000 bytes first: MP4, not APM.
        assert_eq!(named(b"\0\x20\0\0mdat\0\0\0\0").ok(), Some(Container::Mp4));
        assert_eq!(named(b"\0\x20\x01\0\0\0\0\0").ok(), Some(Container::Apm));
        for short in [&b""[..], b"\0\0\0\x14ftyp"[..7].as_ref()] {
            assert!(matches!(
                named(short),
                Err(Error::Malformed(Malformed { offset: 0, .. }))
            ));
        }
    }

    #[test]
    fn probe_matroska_dispatches_to_the_matroska_probe() {
        let result = probe(&mut SliceSource::new(b"\x1A\x45\xDF\xA3\x9F\x42\x86\x81\x01"));
        assert!(matches!(result, Err(Error::Malformed(_))));
    }

    fn chapter(id: i64, start: u64, num: u64, den: u64) -> Chapter {
        Chapter {
            id,
            time_base: Rational { num, den },
            start,
            end: None,
            tags: Vec::new(),
        }
    }

    #[test]
    fn fill_ends_uses_the_next_start_and_the_file_end() {
        let mut chapters = vec![chapter(2, 5_000, 1, 1_000), chapter(1, 0, 1, 1_000)];
        let duration = TimeValue {
            ticks: 10,
            time_base: Rational { num: 1, den: 1 },
        };
        let start = TimeValue {
            ticks: 0,
            time_base: Rational { num: 1, den: 1 },
        };
        assert!(Chapter::fill_ends(&mut chapters, Some(duration), Some(start)));
        assert_eq!(
            chapters.iter().map(|c| c.end).collect::<Vec<_>>(),
            [Some(10_000), Some(5_000)]
        );
        let mut unknown_start = vec![chapter(1, 0, 1, 1_000)];
        assert!(!Chapter::fill_ends(&mut unknown_start, Some(duration), None));
        assert_eq!(unknown_start[0].end, None);
    }

    /// Time bases near 2^64 made the `u128` products overflow (a panic in a debug build, a wrong order in
    /// a release build). Now the ends stay unknown.
    #[test]
    fn fill_ends_with_huge_time_bases_leaves_the_ends_unknown() {
        let mut chapters = vec![chapter(1, u64::MAX, u64::MAX, 3), chapter(2, u64::MAX - 1, 7, u64::MAX)];
        assert!(!Chapter::fill_ends(&mut chapters, None, None));
        assert!(chapters.iter().all(|c| c.end.is_none()));
        let huge = TimeValue {
            ticks: u64::MAX,
            time_base: Rational { num: u64::MAX, den: 1 },
        };
        let mut one = vec![chapter(1, 0, 1, 1_000)];
        assert!(!Chapter::fill_ends(&mut one, Some(huge), Some(huge)));
        assert_eq!(one[0].end, None);
    }
}
