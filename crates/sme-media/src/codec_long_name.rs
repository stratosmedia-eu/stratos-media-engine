// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. Modified: the long names of the codecs in SME's table as a Rust match, 2026-10-23.
// Derived from: ffmpeg/libavcodec/codec_desc.c @ 1041abdc962f

//! `codec_long_name` as ffprobe prints it: the `long_name` of FFmpeg's codec descriptor, for the codecs in
//! [`CodecId`]'s table. A codec outside the table has none known.

use crate::codec::CodecId;

/// The long name of `codec`, `None` for [`CodecId::Other`].
pub fn long_name(codec: &CodecId) -> Option<&'static str> {
    Some(match codec {
        CodecId::H264 => "H.264 / AVC / MPEG-4 AVC / MPEG-4 part 10",
        CodecId::Hevc => "H.265 / HEVC (High Efficiency Video Coding)",
        CodecId::Av1 => "Alliance for Open Media AV1",
        CodecId::Vp9 => "Google VP9",
        CodecId::Vp8 => "On2 VP8",
        CodecId::Mpeg1Video => "MPEG-1 video",
        CodecId::Mpeg2Video => "MPEG-2 video",
        CodecId::Vc1 => "SMPTE VC-1",
        CodecId::Mpeg4 => "MPEG-4 part 2",
        CodecId::Mjpeg => "Motion JPEG",
        CodecId::Aac => "AAC (Advanced Audio Coding)",
        CodecId::Ac3 => "ATSC A/52A (AC-3)",
        CodecId::Eac3 => "ATSC A/52B (AC-3, E-AC-3)",
        CodecId::Opus => "Opus (Opus Interactive Audio Codec)",
        CodecId::Flac => "FLAC (Free Lossless Audio Codec)",
        CodecId::Mp3 => "MP3 (MPEG audio layer 3)",
        CodecId::Mp2 => "MP2 (MPEG audio layer 2)",
        CodecId::Vorbis => "Vorbis",
        CodecId::PcmS16le => "PCM signed 16-bit little-endian",
        CodecId::AdpcmAdx => "SEGA CRI ADX ADPCM",
        CodecId::AdpcmEaMaxisXa => "ADPCM Electronic Arts Maxis CDROM XA",
        CodecId::DerfDpcm => "DPCM Xilam DERF",
        CodecId::AdpcmPsx => "ADPCM Playstation",
        CodecId::AdpcmThp => "ADPCM Nintendo THP",
        CodecId::AdpcmThpLe => "ADPCM Nintendo THP (Little-Endian)",
        CodecId::AdpcmImaRad => "ADPCM IMA Radical",
        CodecId::AdpcmImaWav => "ADPCM IMA WAV",
        CodecId::AdpcmYamaha => "ADPCM Yamaha",
        CodecId::AdpcmImaApc => "ADPCM IMA CRYO APC",
        CodecId::AdpcmImaAlp => "ADPCM IMA High Voltage Software ALP",
        CodecId::Codec2 => "codec2 (very low bitrate speech codec)",
        CodecId::AdpcmImaApm => "ADPCM IMA Ubisoft APM",
        CodecId::AdpcmImaWs => "ADPCM IMA Westwood",
        CodecId::AdpcmImaSsi => "ADPCM IMA Simon & Schuster Interactive",
        CodecId::PcmS16bePlanar => "PCM signed 16-bit big-endian planar",
        CodecId::PcmS16be => "PCM signed 16-bit big-endian",
        CodecId::PcmU8 => "PCM unsigned 8-bit",
        CodecId::PcmS8 => "PCM signed 8-bit",
        CodecId::PcmAlaw => "PCM A-law / G.711 A-law",
        CodecId::PcmMulaw => "PCM mu-law / G.711 mu-law",
        CodecId::PcmS24le => "PCM signed 24-bit little-endian",
        CodecId::PcmS24be => "PCM signed 24-bit big-endian",
        CodecId::PcmS32le => "PCM signed 32-bit little-endian",
        CodecId::PcmS32be => "PCM signed 32-bit big-endian",
        CodecId::PcmF32le => "PCM 32-bit floating point little-endian",
        CodecId::PcmF32be => "PCM 32-bit floating point big-endian",
        CodecId::PcmF64le => "PCM 64-bit floating point little-endian",
        CodecId::PcmF64be => "PCM 64-bit floating point big-endian",
        CodecId::Dts => "DCA (DTS Coherent Acoustics)",
        CodecId::TrueHd => "TrueHD",
        CodecId::Ac4 => "AC-4",
        CodecId::Alac => "ALAC (Apple Lossless Audio Codec)",
        CodecId::WavPack => "WavPack",
        CodecId::Tta => "TTA (True Audio)",
        CodecId::DsdLsbfPlanar => "DSD (Direct Stream Digital), least significant bit first, planar",
        CodecId::DsdMsbfPlanar => "DSD (Direct Stream Digital), most significant bit first, planar",
        CodecId::WmaV2 => "Windows Media Audio 2",
        CodecId::WmaPro => "Windows Media Audio 9 Professional",
        CodecId::Qcelp => "QCELP / PureVoice",
        CodecId::Evrc => "EVRC (Enhanced Variable Rate Codec)",
        CodecId::Smv => "SMV (Selectable Mode Vocoder)",
        CodecId::FourGv => "4GV (Fourth Generation Vocoder)",
        CodecId::TwinVq => "VQF TwinVQ",
        CodecId::Musepack7 => "Musepack SV7",
        CodecId::Musepack8 => "Musepack SV8",
        CodecId::Ape => "Monkey's Audio",
        CodecId::Tak => "TAK (Tom's lossless Audio Kompressor)",
        CodecId::Subrip => "SubRip subtitle",
        CodecId::MovText => "MOV text",
        CodecId::Ass => "ASS (Advanced SSA) subtitle",
        CodecId::WebVtt => "WebVTT subtitle",
        CodecId::HdmvPgs => "HDMV Presentation Graphic Stream subtitles",
        CodecId::PcmDvd => "PCM signed 20|24-bit big-endian",
        CodecId::DvdNav => "DVD Nav packet",
        CodecId::DvdSubtitle => "DVD subtitles",
        CodecId::DvbSubtitle => "DVB subtitles",
        CodecId::DvbTeletext => "DVB teletext",
        CodecId::Ttf => "TrueType font",
        CodecId::Otf => "OpenType font",
        CodecId::BinData => "binary data",
        CodecId::Png => "PNG (Portable Network Graphics) image",
        CodecId::Atrac3 => "ATRAC3 (Adaptive TRansform Acoustic Coding 3)",
        CodecId::Theora => "Theora",
        CodecId::Speex => "Speex",
        CodecId::Other(_) => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_name_is_the_ffmpeg_descriptor_text() {
        assert_eq!(
            long_name(&CodecId::H264),
            Some("H.264 / AVC / MPEG-4 AVC / MPEG-4 part 10")
        );
        assert_eq!(long_name(&CodecId::Aac), Some("AAC (Advanced Audio Coding)"));
        assert_eq!(long_name(&CodecId::Other("x".into())), None);
    }
}
