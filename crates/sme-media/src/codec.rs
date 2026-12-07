// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Codec identifiers of the probe model, one per row of `corpus/golden/specs/codec-ids.json` (from
//! the design notes), with the name ffprobe prints (`codec_name`), the Matroska `CodecID`s and the
//! MP4 sample-entry four-character codes that map to it. One table, so the containers cannot disagree.

/// A codec the probe can name. Anything else is [`CodecId::Other`] with the container's own identifier.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum CodecId {
    /// H.264 / AVC.
    H264,
    /// H.265 / HEVC.
    Hevc,
    /// AV1.
    Av1,
    /// VP9.
    Vp9,
    /// VP8.
    Vp8,
    /// MPEG-2 video (also MPEG-1 in Matroska's `V_MPEG1`).
    Mpeg2Video,
    /// MPEG-1 video elementary stream.
    Mpeg1Video,
    /// VC-1.
    Vc1,
    /// MPEG-4 Part 2.
    Mpeg4,
    /// Motion JPEG.
    Mjpeg,
    /// AAC.
    Aac,
    /// AC-3.
    Ac3,
    /// E-AC-3.
    Eac3,
    /// Opus.
    Opus,
    /// FLAC.
    Flac,
    /// MP3.
    Mp3,
    /// MP2.
    Mp2,
    /// Vorbis.
    Vorbis,
    /// PCM, signed 8-bit.
    PcmS8,
    /// PCM, A-law.
    PcmAlaw,
    /// PCM, mu-law.
    PcmMulaw,
    /// PCM, signed 16-bit little-endian.
    PcmS16le,
    /// PCM, signed 16-bit big-endian.
    PcmS16be,
    /// PCM, unsigned 8-bit.
    PcmU8,
    /// CRI ADX ADPCM (ADX).
    AdpcmAdx,
    /// Electronic Arts Maxis CDROM XA ADPCM (XA).
    AdpcmEaMaxisXa,
    /// DPCM of Xilam DERF (ADP).
    DerfDpcm,
    /// PlayStation PSX ADPCM (SVAG).
    AdpcmPsx,
    /// Nintendo THP ADPCM (RSD).
    AdpcmThp,
    /// Nintendo THP Little-Endian ADPCM (RSD).
    AdpcmThpLe,
    /// Radical IMA ADPCM (RSD).
    AdpcmImaRad,
    /// WAV IMA ADPCM (RSD).
    AdpcmImaWav,
    /// Yamaha ADPCM of SMAF files.
    AdpcmYamaha,
    /// IMA ADPCM of LEGO Racers (ALP).
    AdpcmImaAlp,
    /// Codec2 speech (`.c2`).
    Codec2,
    /// IMA ADPCM of CRYO (APC).
    AdpcmImaApc,
    /// IMA ADPCM of Ubisoft (APM).
    AdpcmImaApm,
    /// IMA ADPCM of Westwood (AUD).
    AdpcmImaWs,
    /// IMA ADPCM of Simon & Schuster Interactive (KVAG).
    AdpcmImaSsi,
    /// Big-endian 16-bit planar PCM (AST).
    PcmS16bePlanar,
    /// PCM, signed 24-bit little-endian.
    PcmS24le,
    /// PCM, signed 24-bit big-endian.
    PcmS24be,
    /// PCM, signed 32-bit little-endian.
    PcmS32le,
    /// PCM, signed 32-bit big-endian.
    PcmS32be,
    /// PCM, 32-bit float little-endian.
    PcmF32le,
    /// PCM, 32-bit float big-endian.
    PcmF32be,
    /// PCM, 64-bit float little-endian.
    PcmF64le,
    /// PCM, 64-bit float big-endian.
    PcmF64be,
    /// DTS.
    Dts,
    /// Dolby TrueHD.
    TrueHd,
    /// AC-4.
    Ac4,
    /// ALAC.
    Alac,
    /// WavPack.
    WavPack,
    /// True Audio.
    Tta,
    /// DSD least significant bit first, planar (DSF).
    DsdLsbfPlanar,
    /// DSD most significant bit first, planar (DSF).
    DsdMsbfPlanar,
    /// Windows Media Audio 2 (xWMA).
    WmaV2,
    /// Windows Media Audio 9 Professional (xWMA).
    WmaPro,
    /// QCELP (QCP).
    Qcelp,
    /// EVRC (QCP).
    Evrc,
    /// SMV (QCP).
    Smv,
    /// 4GV (QCP).
    FourGv,
    /// TwinVQ (VQF).
    TwinVq,
    /// Musepack SV7 (MPC).
    Musepack7,
    /// Musepack SV8 (MPC).
    Musepack8,
    /// Monkey's Audio (APE).
    Ape,
    /// TAK.
    Tak,
    /// SubRip text (`S_TEXT/UTF8` in Matroska).
    Subrip,
    /// 3GPP timed text in MP4 (ffprobe's `mov_text`).
    MovText,
    /// ASS / SSA.
    Ass,
    /// WebVTT.
    WebVtt,
    /// PGS (Blu-ray) bitmaps.
    HdmvPgs,
    /// VobSub (DVD) bitmaps.
    DvdSubtitle,
    /// LPCM stored in a DVD private audio stream.
    PcmDvd,
    /// DVD navigation data packet.
    DvdNav,
    /// DVB bitmaps.
    DvbSubtitle,
    /// DVB teletext.
    DvbTeletext,
    /// A TrueType font attachment (Matroska).
    Ttf,
    /// An OpenType font attachment (Matroska).
    Otf,
    /// An attachment of the `binary` MIME type (Matroska).
    BinData,
    /// PNG image (cover art).
    Png,
    /// ATRAC3 (Adaptive TRansform Acoustic Coding 3).
    Atrac3,
    /// Theora video (TAIL-07).
    Theora,
    /// Speex speech audio (TAIL-07).
    Speex,
    /// Not in the table: the container's own identifier (a Matroska `CodecID`, an MP4 four-character code as text).
    Other(String),
}

/// One row: codec, ffprobe name, Matroska CodecIDs, MP4 sample-entry codes.
type Row = (
    CodecId,
    &'static str,
    &'static [&'static str],
    &'static [&'static [u8; 4]],
);

/// The rows of codec-ids.json. VC-1 and AC-4 have no plain Matroska ID there (they come through `V_MS/VFW/FOURCC` /
/// FFmpeg's tag table), so PROBE-03 matches them from the private data. SRT's row names two ffprobe codecs: `subrip`
/// (Matroska) and `mov_text` (MP4), hence 30 rows for 29 entries.
const TABLE: &[Row] = &[
    (
        CodecId::H264,
        "h264",
        &["V_MPEG4/ISO/AVC"],
        &[b"avc1", b"avc2", b"avc3", b"avc4", b"dva1"],
    ),
    (CodecId::Hevc, "hevc", &["V_MPEGH/ISO/HEVC"], &[b"hvc1", b"hev1"]),
    (CodecId::Av1, "av1", &["V_AV1"], &[b"av01"]),
    (CodecId::Vp9, "vp9", &["V_VP9"], &[b"vp09"]),
    (CodecId::Vp8, "vp8", &["V_VP8"], &[b"vp08"]),
    (
        CodecId::Mpeg2Video,
        "mpeg2video",
        &["V_MPEG2", "V_MPEG1"],
        &[b"mp2v", b"m2v1", b"hdv1", b"xdv1"],
    ),
    (CodecId::Vc1, "vc1", &[], &[b"vc-1"]),
    (
        CodecId::Mpeg4,
        "mpeg4",
        &["V_MPEG4/ISO/ASP", "V_MPEG4/ISO/SP", "V_MPEG4/ISO/AP"],
        &[b"mp4v"],
    ),
    (CodecId::Mjpeg, "mjpeg", &["V_MJPEG"], &[b"mjpa", b"jpeg"]),
    (CodecId::Aac, "aac", &["A_AAC"], &[b"mp4a"]),
    (CodecId::Ac3, "ac3", &["A_AC3"], &[b"ac-3"]),
    (CodecId::Eac3, "eac3", &["A_EAC3"], &[b"ec-3"]),
    (CodecId::Opus, "opus", &["A_OPUS", "A_OPUS/EXPERIMENTAL"], &[b"Opus"]),
    (CodecId::Flac, "flac", &["A_FLAC"], &[b"fLaC"]),
    (CodecId::Mp3, "mp3", &["A_MPEG/L3"], &[b".mp3"]),
    (CodecId::Mp2, "mp2", &["A_MPEG/L2"], &[b".mp2"]),
    (CodecId::Vorbis, "vorbis", &["A_VORBIS"], &[]),
    (CodecId::PcmS16le, "pcm_s16le", &["A_PCM/INT/LIT"], &[b"sowt"]),
    (CodecId::PcmS16be, "pcm_s16be", &["A_PCM/INT/BIG"], &[b"twos"]),
    (CodecId::PcmU8, "pcm_u8", &[], &[b"raw "]),
    (CodecId::AdpcmAdx, "adpcm_adx", &[], &[]),
    (CodecId::AdpcmEaMaxisXa, "adpcm_ea_maxis_xa", &[], &[]),
    (CodecId::DerfDpcm, "derf_dpcm", &[], &[]),
    (CodecId::AdpcmPsx, "adpcm_psx", &[], &[]),
    (CodecId::AdpcmThp, "adpcm_thp", &[], &[]),
    (CodecId::AdpcmThpLe, "adpcm_thp_le", &[], &[]),
    (CodecId::AdpcmImaRad, "adpcm_ima_rad", &[], &[]),
    (CodecId::AdpcmImaWav, "adpcm_ima_wav", &[], &[]),
    (CodecId::AdpcmYamaha, "adpcm_yamaha", &[], &[]),
    (CodecId::AdpcmImaAlp, "adpcm_ima_alp", &[], &[]),
    (CodecId::Codec2, "codec2", &[], &[]),
    (CodecId::AdpcmImaApc, "adpcm_ima_apc", &[], &[]),
    (CodecId::AdpcmImaApm, "adpcm_ima_apm", &[], &[]),
    (CodecId::AdpcmImaWs, "adpcm_ima_ws", &[], &[]),
    (CodecId::AdpcmImaSsi, "adpcm_ima_ssi", &[], &[]),
    (CodecId::PcmS16bePlanar, "pcm_s16be_planar", &[], &[]),
    (CodecId::PcmS8, "pcm_s8", &[], &[]),
    (CodecId::PcmAlaw, "pcm_alaw", &[], &[]),
    (CodecId::PcmMulaw, "pcm_mulaw", &[], &[]),
    (CodecId::PcmS24le, "pcm_s24le", &[], &[]),
    (CodecId::PcmS24be, "pcm_s24be", &[], &[b"in24"]),
    (CodecId::PcmS32le, "pcm_s32le", &[], &[]),
    (CodecId::PcmS32be, "pcm_s32be", &[], &[b"in32"]),
    (CodecId::PcmF32le, "pcm_f32le", &[], &[]),
    (CodecId::PcmF32be, "pcm_f32be", &[], &[b"fl32"]),
    (CodecId::PcmF64le, "pcm_f64le", &[], &[]),
    (CodecId::PcmF64be, "pcm_f64be", &[], &[b"fl64"]),
    (CodecId::Dts, "dts", &["A_DTS"], &[b"dtsc", b"dtsh", b"dtsl", b"dtse"]),
    (CodecId::TrueHd, "truehd", &["A_TRUEHD"], &[b"mlpa"]),
    (CodecId::Ac4, "ac4", &["A_AC4"], &[b"ac-4"]),
    (CodecId::Alac, "alac", &["A_ALAC"], &[b"alac"]),
    (CodecId::WavPack, "wavpack", &[], &[]),
    (CodecId::Tta, "tta", &[], &[]),
    (CodecId::DsdLsbfPlanar, "dsd_lsbf_planar", &[], &[]),
    (CodecId::DsdMsbfPlanar, "dsd_msbf_planar", &[], &[]),
    (CodecId::WmaV2, "wmav2", &[], &[]),
    (CodecId::WmaPro, "wmapro", &[], &[]),
    (CodecId::Qcelp, "qcelp", &[], &[]),
    (CodecId::Evrc, "evrc", &[], &[]),
    (CodecId::Smv, "smv", &[], &[]),
    (CodecId::FourGv, "4gv", &[], &[]),
    (CodecId::TwinVq, "twinvq", &[], &[]),
    (CodecId::Musepack7, "musepack7", &[], &[]),
    (CodecId::Musepack8, "musepack8", &[], &[]),
    (CodecId::Ape, "ape", &[], &[]),
    (CodecId::Tak, "tak", &[], &[]),
    (CodecId::Subrip, "subrip", &["S_TEXT/UTF8"], &[]),
    (CodecId::MovText, "mov_text", &[], &[b"tx3g"]),
    (
        CodecId::Ass,
        "ass",
        &["S_TEXT/ASS", "S_TEXT/SSA", "S_ASS", "S_SSA"],
        &[],
    ),
    (CodecId::WebVtt, "webvtt", &["S_TEXT/WEBVTT"], &[]),
    (CodecId::HdmvPgs, "hdmv_pgs_subtitle", &["S_HDMV/PGS"], &[]),
    (CodecId::Mpeg1Video, "mpeg1video", &[], &[]),
    (CodecId::PcmDvd, "pcm_dvd", &[], &[]),
    (CodecId::DvdNav, "dvd_nav_packet", &[], &[]),
    (CodecId::DvdSubtitle, "dvd_subtitle", &["S_VOBSUB"], &[]),
    (CodecId::DvbSubtitle, "dvb_subtitle", &["S_DVBSUB"], &[]),
    (CodecId::DvbTeletext, "dvb_teletext", &[], &[]),
    // Attachments have no `CodecID`: FFmpeg names them from the MIME type (see `matroska::attachment_codec`).
    (CodecId::Ttf, "ttf", &[], &[]),
    (CodecId::Otf, "otf", &[], &[]),
    (CodecId::BinData, "bin_data", &[], &[]),
    (CodecId::Png, "png", &[], &[b"png "]),
    (CodecId::Atrac3, "atrac3", &[], &[]),
    (CodecId::Theora, "theora", &[], &[]),
    (CodecId::Speex, "speex", &[], &[]),
];

impl CodecId {
    /// The name ffprobe prints as `codec_name`; `unknown` for [`CodecId::Other`].
    #[must_use]
    pub fn ffprobe_name(&self) -> &'static str {
        TABLE
            .iter()
            .find(|(codec, ..)| codec == self)
            .map_or("unknown", |(_, name, ..)| name)
    }

    /// The codec for a Matroska `CodecID` string; [`CodecId::Other`] when it is not in the table.
    #[must_use]
    pub fn from_matroska(codec_id: &str) -> Self {
        TABLE
            .iter()
            .find(|(_, _, ids, _)| ids.contains(&codec_id))
            .map_or_else(|| Self::Other(codec_id.to_owned()), |(codec, ..)| codec.clone())
    }

    /// The codec for an MP4 sample-entry type; [`CodecId::Other`] (the code as Latin-1 text) when it is not in the
    /// table.
    #[must_use]
    pub fn from_mp4_fourcc(fourcc: [u8; 4]) -> Self {
        TABLE.iter().find(|(.., codes)| codes.contains(&&fourcc)).map_or_else(
            || Self::Other(fourcc.iter().map(|&b| char::from(b)).collect()),
            |(codec, ..)| codec.clone(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ffprobe_name_every_known_codec_has_its_name() {
        for (codec, name, ..) in TABLE {
            assert_eq!(codec.ffprobe_name(), *name);
        }
        assert_eq!(CodecId::Other("V_X".to_owned()).ffprobe_name(), "unknown");
    }

    #[test]
    fn from_matroska_known_and_unknown_ids() {
        assert_eq!(CodecId::from_matroska("V_MPEG4/ISO/AVC"), CodecId::H264);
        assert_eq!(CodecId::from_matroska("S_SSA"), CodecId::Ass);
        assert_eq!(CodecId::from_matroska("V_NOPE"), CodecId::Other("V_NOPE".to_owned()));
    }

    #[test]
    fn from_mp4_fourcc_known_and_unknown_codes() {
        assert_eq!(CodecId::from_mp4_fourcc(*b"avc3"), CodecId::H264);
        assert_eq!(CodecId::from_mp4_fourcc(*b"tx3g"), CodecId::MovText);
        assert_eq!(
            CodecId::from_mp4_fourcc(*b"zz\xFF9"),
            CodecId::Other("zz\u{FF}9".to_owned())
        );
    }

    #[test]
    fn table_has_one_row_per_supported_codec() {
        assert_eq!(TABLE.len(), 84);
        assert_eq!(CodecId::DvbTeletext.ffprobe_name(), "dvb_teletext");
        assert_eq!(CodecId::Mpeg1Video.ffprobe_name(), "mpeg1video");
        assert_eq!(CodecId::PcmDvd.ffprobe_name(), "pcm_dvd");
        assert_eq!(CodecId::DvdNav.ffprobe_name(), "dvd_nav_packet");
        for (i, (codec, ..)) in TABLE.iter().enumerate() {
            assert!(!TABLE[..i].iter().any(|(c, ..)| c == codec), "duplicate {codec:?}");
        }
    }
}
