// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2005  Mans Rullgard <mans@mansr.com>
// Copyright (c) Stratos Contributors. Modified: X264_init's option mapping, X264_frame and the header handling ported
// to Rust over sme-x264-sys, 2026-11-06.
// Derived from: ffmpeg/libavcodec/libx264.c @ 1041abdc962f

//! x264 as FFmpeg's `libx264` encoder drives it (VID-02b, E-11), for the GPL build: [`Options`] are the command
//! line's settings, [`StreamParams`] what the filter graph hands the encoder, and [`H264Encoder::open`] builds the
//! `x264_param_t` exactly as `X264_init` in FFmpeg 8.1.3's `libavcodec/libx264.c` does, so the same x264 gives the
//! same bytes (including the SEI that names x264's options). [`H264Encoder::encode`] is `X264_frame` + `encode_nals`:
//! the SEI goes in front of the first packet, the extradata is the Annex B SPS and PPS (the muxer asks for global
//! headers, so `b_repeat_headers` is off), timestamps come back reordered.
//!
//! This file is ported LGPL code; it lives under `crates/gpl/` because it calls x264 (GPL). Options `libx264.c` has
//! that the engine's command lines never set are left at FFmpeg's defaults here, and the route sends lines using them
//! to the fallback.

#![forbid(unsafe_code)]

use sme_x264_sys::{
    Encoder, NAL_PPS, NAL_SEI, NAL_SPS, Param, PictureIn, X264_CSP_I420, X264_PARAM_ALLOC_FAILED, X264_PARAM_BAD_NAME,
    X264_TYPE_AUTO, X264_TYPE_KEYFRAME,
};
use std::ffi::CString;

pub use sme_x264_sys::X264_BUILD;

/// x264's own log level for the encoder (x264's logger writes to stderr): warnings, as FFmpeg's `-v warning` shows
/// them. The level changes no byte of the stream (x264 uses it only for statistics it prints).
const LOG_LEVEL: i32 = 1;

/// `AVCOL_RANGE_JPEG`.
const AVCOL_RANGE_JPEG: i32 = 2;
/// `AVCOL_*_UNSPECIFIED` is 2 for primaries, transfer and matrix, 0 for range and chroma location.
const AVCOL_UNSPECIFIED: i32 = 2;

/// Why the encoder could not be opened or used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EncodeError {
    /// An option x264 or FFmpeg's mapping refuses (FFmpeg fails the same command); the text names it.
    Option(String),
    /// x264 refused to open or to encode; the status or reason.
    Native(&'static str, i32),
}

impl std::fmt::Display for EncodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Option(text) => f.write_str(text),
            Self::Native(call, status) => write!(f, "{call} returned {status}"),
        }
    }
}

impl std::error::Error for EncodeError {}

/// The `libx264` options of a command line (FFmpeg's names), with FFmpeg's defaults.
#[derive(Debug, Clone, PartialEq)]
pub struct Options {
    /// `-preset` (default `medium`).
    pub preset: String,
    /// `-tune`.
    pub tune: Option<String>,
    /// `-profile` (the private string option; `-profile:v:0 high`).
    pub profile: Option<String>,
    /// `-level` (the private string option, parsed by x264: `41` or `4.1`).
    pub level: Option<String>,
    /// `-crf` (`-1` = not set).
    pub crf: f32,
    /// `-b:v` in bit/s (0 = not set).
    pub bit_rate: i64,
    /// `-maxrate` in bit/s.
    pub rc_max_rate: i64,
    /// `-bufsize` in bits.
    pub rc_buffer_size: i64,
    /// `-sc_threshold` (`-1` = x264's own).
    pub sc_threshold: i32,
    /// `-x264opts` (`key=value:key=value`, a bare key means `1`).
    pub x264opts: Option<String>,
    /// `-threads` (0 = x264 decides from the CPU count, FFmpeg's default for libx264).
    pub threads: i32,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            preset: "medium".to_owned(),
            tune: None,
            profile: None,
            level: None,
            crf: -1.0,
            bit_rate: 0,
            rc_max_rate: 0,
            rc_buffer_size: 0,
            sc_threshold: -1,
            x264opts: None,
            threads: 0,
        }
    }
}

/// What the encoder context holds when FFmpeg opens it from the first filtered frame (`enc_open` in
/// `fftools/ffmpeg_enc.c`): picture size, aspect ratio, time base and frame rate, colour properties.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamParams {
    /// Width in pixels.
    pub width: i32,
    /// Height in pixels.
    pub height: i32,
    /// The sample aspect ratio, already reduced to terms of at most 4096 (`av_reduce(.., 4096)`, which `X264_init`
    /// does); (0, 1) when unknown.
    pub sar: (i32, i32),
    /// The encoder time base (`1/frame rate` for the CFR output of FFmpeg's command line).
    pub time_base: (i32, i32),
    /// The frame rate (`framerate`); (0, 0) when unknown.
    pub framerate: (i32, i32),
    /// `color_range` (`AVColorRange`: 0 unspecified, 1 limited, 2 full).
    pub color_range: i32,
    /// `colorspace` (`AVColorSpace`, 2 = unspecified).
    pub colorspace: i32,
    /// `color_primaries` (2 = unspecified).
    pub color_primaries: i32,
    /// `color_trc` (2 = unspecified).
    pub color_trc: i32,
    /// `chroma_sample_location` (0 = unspecified).
    pub chroma_location: i32,
}

/// The coded picture buffer properties `X264_init` exports (`AVCPBProperties`), which the MP4 muxer writes into
/// `btrt`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CpbProperties {
    /// `buffer_size` in bits.
    pub buffer_size: i64,
    /// `max_bitrate` in bit/s.
    pub max_bitrate: i64,
    /// `avg_bitrate` in bit/s.
    pub avg_bitrate: i64,
}

/// One frame to encode: planar 8-bit 4:2:0, with its time in the encoder time base.
#[derive(Debug, Clone, Copy)]
pub struct Frame<'a> {
    /// Y, U and V.
    pub planes: [&'a [u8]; 3],
    /// Row strides.
    pub strides: [usize; 3],
    /// Presentation time.
    pub pts: i64,
    /// FFmpeg's forced key frame (`pict_type = AV_PICTURE_TYPE_I`).
    pub key: bool,
}

/// One encoded frame: Annex B NAL units (x264's default output), as FFmpeg's packet holds them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Packet {
    /// The bytes (the first packet starts with x264's SEI).
    pub data: Vec<u8>,
    /// Presentation time (encoder time base).
    pub pts: i64,
    /// Decode time.
    pub dts: i64,
    /// A random access point (`AV_PKT_FLAG_KEY`).
    pub key: bool,
}

/// An open libx264 encoder.
pub struct H264Encoder {
    encoder: Encoder,
    /// x264's SEI until it has been written in front of the first packet.
    sei: Option<Vec<u8>>,
    extradata: Vec<u8>,
    cpb: CpbProperties,
    has_b_frames: i32,
}

/// `x264_param_parse` with FFmpeg's error mapping (`parse_opts`).
fn parse(param: &mut Param, name: &str, value: &str) -> Result<(), EncodeError> {
    let (Ok(n), Ok(v)) = (CString::new(name), CString::new(value)) else {
        return Err(EncodeError::Option(format!("bad option '{name}': '{value}'")));
    };
    match param.parse(&n, &v) {
        0.. => Ok(()),
        X264_PARAM_BAD_NAME => Err(EncodeError::Option(format!("bad option '{name}': '{value}'"))),
        X264_PARAM_ALLOC_FAILED => Err(EncodeError::Option(format!("out of memory parsing option '{name}'"))),
        _ => Err(EncodeError::Option(format!("bad value for '{name}': '{value}'"))),
    }
}

/// `sscanf(p, "%4095[^:=]=%4095[^:]", param, val)` over one `-x264opts` item: the key up to `:` or `=` (at most 4095
/// bytes), then, after an `=`, the value up to `:`. `None` value when there is no `=` or nothing after it (FFmpeg then
/// passes `"1"`); an empty key matches nothing and leaves both buffers empty.
fn scan_x264opt(item: &str) -> (&str, Option<&str>) {
    const MAX: usize = 4095;
    let bytes = item.as_bytes();
    let key_len = bytes.iter().take_while(|&&b| b != b':' && b != b'=').count();
    if key_len == 0 {
        return ("", None);
    }
    let key = cut(item, key_len.min(MAX));
    if key_len > MAX || bytes.get(key_len) != Some(&b'=') {
        return (key, None);
    }
    let rest = item.get(key_len + 1..).unwrap_or("");
    let value_len = rest.bytes().take_while(|&b| b != b':').count();
    if value_len == 0 {
        return (key, None);
    }
    (key, Some(cut(rest, value_len.min(MAX))))
}

/// The first `len` bytes of `text`, shortened to a character boundary.
fn cut(text: &str, mut len: usize) -> &str {
    while !text.is_char_boundary(len) {
        len -= 1;
    }
    text.get(..len).unwrap_or("")
}

impl H264Encoder {
    /// `X264_init`: builds the parameters, opens x264 and reads its headers (the muxer asks for global headers).
    ///
    /// # Errors
    ///
    /// [`EncodeError::Option`] for anything FFmpeg refuses too (a bad preset, profile, level or `-x264opts` item);
    /// [`EncodeError::Native`] when x264 does not open or gives no headers.
    pub fn open(options: &Options, stream: &StreamParams) -> Result<Self, EncodeError> {
        let mut param = Param::new();
        // `x4->params.b_deblocking_filter = avctx->flags & AV_CODEC_FLAG_LOOP_FILTER;` is overwritten by the preset
        // call below, which starts from x264's defaults again; FFmpeg's `preset` option always has a value.
        let preset = CString::new(options.preset.as_str()).map_err(|_| EncodeError::Option("preset".to_owned()))?;
        let tune = options
            .tune
            .as_deref()
            .map(CString::new)
            .transpose()
            .map_err(|_| EncodeError::Option("tune".to_owned()))?;
        if param.default_preset(Some(&preset), tune.as_deref()) < 0 {
            return Err(EncodeError::Option(format!(
                "Error setting preset/tune {}/{}.",
                options.preset,
                options.tune.as_deref().unwrap_or("(null)")
            )));
        }
        param.set_log_level(LOG_LEVEL);
        let mut f = param.fields();
        f.csp = X264_CSP_I420; // convert_pix_fmt(AV_PIX_FMT_YUV420P)
        f.bitdepth = 8;
        param.set_fields(&f);

        if options.bit_rate != 0 {
            if options.bit_rate / 1000 > i64::from(i32::MAX) || options.rc_max_rate / 1000 > i64::from(i32::MAX) {
                return Err(EncodeError::Option(format!(
                    "bit_rate and rc_max_rate > {}000 not supported by libx264",
                    i32::MAX
                )));
            }
            parse(&mut param, "bitrate", &(options.bit_rate / 1000).to_string())?;
        }
        // `rc.i_vbv_buffer_size = rc_buffer_size / 1000; rc.i_vbv_max_bitrate = rc_max_rate / 1000;` (C division).
        let vbv_buffer = i32::try_from(options.rc_buffer_size / 1000)
            .map_err(|_| EncodeError::Option("bufsize out of range".to_owned()))?;
        let vbv_max = i32::try_from(options.rc_max_rate / 1000)
            .map_err(|_| EncodeError::Option("maxrate out of range".to_owned()))?;
        parse(&mut param, "vbv-bufsize", &vbv_buffer.to_string())?;
        parse(&mut param, "vbv-maxrate", &vbv_max.to_string())?;
        // `rc.b_stat_write = flags & PASS1` (0) and no second pass: CRF when `-crf` is set.
        if options.crf >= 0.0 {
            parse(&mut param, "crf", &format_float(options.crf))?;
        }
        if let Some(level) = &options.level {
            parse(&mut param, "level", level)
                .map_err(|_| EncodeError::Option(format!("Error parsing option 'level' with value '{level}'.")))?;
        }
        if options.sc_threshold >= 0 {
            // `i_scenecut_threshold = scenechange_threshold` (x264's parser reads a number the same way).
            parse(&mut param, "scenecut", &options.sc_threshold.to_string())?;
        }
        // `refs` is unset (-1): with a level, the reference count is capped by the level's DPB.
        let mut f = param.fields();
        if f.level_idc > 0 {
            let mbn = i64::from(ceil_rshift(stream.width, 4)) * i64::from(ceil_rshift(stream.height, 4));
            if let Some(dpb) = sme_x264_sys::level_dpb(f.level_idc)
                && mbn > 0
            {
                let refs = (i64::from(dpb) / mbn).clamp(1, i64::from(f.frame_reference.max(1)));
                f.frame_reference = i32::try_from(refs).unwrap_or(1);
                param.set_fields(&f);
            }
        }
        param.apply_fastfirstpass();
        if let Some(profile) = &options.profile {
            let c = CString::new(profile.as_str()).map_err(|_| EncodeError::Option("profile".to_owned()))?;
            if param.apply_profile(&c) < 0 {
                return Err(EncodeError::Option(format!("Error setting profile {profile}.")));
            }
        }
        let mut f = param.fields();
        f.width = stream.width;
        f.height = stream.height;
        f.sar = stream.sar;
        let (tb_num, tb_den) = (
            u32::try_from(stream.time_base.0).map_err(|_| EncodeError::Option("time base".to_owned()))?,
            u32::try_from(stream.time_base.1).map_err(|_| EncodeError::Option("time base".to_owned()))?,
        );
        f.timebase = (tb_num, tb_den);
        f.fps = if stream.framerate.0 > 0 && stream.framerate.1 > 0 {
            (stream.framerate.0.unsigned_abs(), stream.framerate.1.unsigned_abs())
        } else {
            (tb_den, tb_num)
        };
        if stream.color_range != 0 {
            f.fullrange = i32::from(stream.color_range == AVCOL_RANGE_JPEG);
        }
        if stream.colorspace != AVCOL_UNSPECIFIED {
            f.colmatrix = stream.colorspace;
        }
        if stream.color_primaries != AVCOL_UNSPECIFIED {
            f.colorprim = stream.color_primaries;
        }
        if stream.color_trc != AVCOL_UNSPECIFIED {
            f.transfer = stream.color_trc;
        }
        if stream.chroma_location != 0 {
            f.chroma_loc = stream.chroma_location - 1;
        }
        param.set_fields(&f);
        // `analyse.b_psnr = flags & PSNR`, `i_threads = thread_count` (no thread_type set), `b_interlaced = flags &
        // INTERLACED_DCT`, `b_open_gop = !(flags & CLOSED_GOP)` (libx264's default flags are `+cgop`), `i_slice_count =
        // slices`, `b_repeat_headers = 0` for the muxer's global header.
        parse(&mut param, "psnr", "0")?;
        parse(&mut param, "threads", &options.threads.to_string())?;
        parse(&mut param, "interlaced", "0")?;
        parse(&mut param, "open-gop", "0")?;
        parse(&mut param, "slices", "0")?;
        parse(&mut param, "repeat-headers", "0")?;
        if let Some(opts) = &options.x264opts {
            let mut rest = Some(opts.as_str());
            while let Some(item) = rest {
                match scan_x264opt(item) {
                    (key, Some(value)) => parse(&mut param, key, value)?,
                    (key, None) => parse(&mut param, key, "1")?,
                }
                rest = item.split_once(':').map(|(_, after)| after);
            }
        }
        let f = param.fields();
        let has_b_frames = match (f.bframe, f.bframe_pyramid) {
            (0, _) => 0,
            (_, 0) => 1,
            _ => 2,
        };
        let mut encoder = Encoder::open(&mut param).ok_or(EncodeError::Native("x264_encoder_open", -1))?;
        let cpb = CpbProperties {
            buffer_size: i64::from(f.vbv_buffer_size) * 1000,
            max_bitrate: i64::from(f.vbv_max_bitrate) * 1000,
            avg_bitrate: i64::from(f.rc_bitrate) * 1000,
        };
        // `set_extradata` with `b_annexb` (x264's default): SPS and PPS concatenated, the SEI kept for the first packet.
        if f.annexb == 0 {
            return Err(EncodeError::Option("annexb=0 is not served".to_owned()));
        }
        let mut extradata = Vec::new();
        let mut sei = None;
        for nal in encoder
            .headers()
            .map_err(|s| EncodeError::Native("x264_encoder_headers", s))?
        {
            if nal.kind == NAL_SEI {
                sei = Some(nal.bytes);
            } else {
                extradata.extend_from_slice(&nal.bytes);
            }
        }
        Ok(Self {
            encoder,
            sei: sei.filter(|s| !s.is_empty()),
            extradata,
            cpb,
            has_b_frames,
        })
    }

    /// The codec extradata: Annex B SPS and PPS.
    pub fn extradata(&self) -> &[u8] {
        &self.extradata
    }

    /// The SPS NAL unit's payload (after its start code) from the extradata, for the `avcC` record.
    pub fn sps_pps(&self) -> (Option<&[u8]>, Option<&[u8]>) {
        let mut sps = None;
        let mut pps = None;
        for nal in annexb_units(&self.extradata) {
            match nal.first().map(|b| i32::from(b & 0x1f)) {
                Some(NAL_SPS) => sps = Some(nal),
                Some(NAL_PPS) => pps = Some(nal),
                _ => {}
            }
        }
        (sps, pps)
    }

    /// The CPB properties (`btrt`).
    pub fn cpb(&self) -> CpbProperties {
        self.cpb
    }

    /// `avctx->has_b_frames` as `X264_init` sets it.
    pub fn has_b_frames(&self) -> i32 {
        self.has_b_frames
    }

    /// `X264_frame`: encodes `frame`, or with `None` drains one delayed frame; `Ok(None)` while x264 holds frames back
    /// (or, draining, when none is left).
    ///
    /// # Errors
    ///
    /// [`EncodeError::Native`] when x264 fails.
    pub fn encode(&mut self, frame: Option<&Frame<'_>>) -> Result<Option<Packet>, EncodeError> {
        let input = frame.map(|f| PictureIn {
            planes: f.planes,
            strides: f.strides,
            pts: f.pts,
            // `forced_idr` is 0: a forced key frame is X264_TYPE_KEYFRAME; any other frame is AV_PICTURE_TYPE_NONE.
            kind: if f.key { X264_TYPE_KEYFRAME } else { X264_TYPE_AUTO },
        });
        loop {
            let out = self
                .encoder
                .encode(input.as_ref())
                .map_err(|s| EncodeError::Native("x264_encoder_encode", s))?;
            if !out.nals.is_empty() {
                // `encode_nals`: the SEI in front of the first frame's NAL units, which x264 writes contiguously.
                let mut data = self.sei.take().unwrap_or_default();
                for nal in &out.nals {
                    data.extend_from_slice(&nal.bytes);
                }
                return Ok(Some(Packet {
                    data,
                    pts: out.pts,
                    dts: out.dts,
                    key: out.keyframe,
                }));
            }
            if frame.is_some() || self.encoder.delayed_frames() == 0 {
                return Ok(None);
            }
        }
    }
}

/// `AV_CEIL_RSHIFT(a, b)` for a non-negative `a`.
fn ceil_rshift(a: i32, b: u32) -> i32 {
    -((-a) >> b)
}

/// A float as `av_opt_set` would print it for x264's parser: the shortest text that reads back as the same `float`
/// (x264 reads it with `atof`, then stores a `float`, as FFmpeg stores the option).
fn format_float(value: f32) -> String {
    format!("{value}")
}

/// The NAL units of an Annex B stream (payloads without start codes).
fn annexb_units(data: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= data.len() {
        if data.get(i..i + 3) == Some(&[0, 0, 1]) {
            starts.push(i + 3);
            i += 3;
        } else {
            i += 1;
        }
    }
    let mut units = Vec::new();
    for (n, &start) in starts.iter().enumerate() {
        let mut end = starts.get(n + 1).map_or(data.len(), |&next| next - 3);
        // A four-byte start code leaves a zero at the end of the unit before it.
        while end > start && data.get(end - 1) == Some(&0) && starts.get(n + 1).is_some() {
            end -= 1;
        }
        if let Some(unit) = data.get(start..end) {
            units.push(unit);
        }
    }
    units
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn x264opts_items_scan_like_sscanf() {
        assert_eq!(scan_x264opt("subme=0:me_range=16"), ("subme", Some("0")));
        assert_eq!(scan_x264opt("open_gop=0"), ("open_gop", Some("0")));
        assert_eq!(scan_x264opt("no-dct-decimate:x=1"), ("no-dct-decimate", None));
        assert_eq!(scan_x264opt("key="), ("key", None));
        assert_eq!(scan_x264opt(":a=1"), ("", None));
    }

    #[test]
    fn ceil_rshift_rounds_up() {
        assert_eq!(ceil_rshift(1920, 4), 120);
        assert_eq!(ceil_rshift(1080, 4), 68);
        assert_eq!(ceil_rshift(1, 4), 1);
    }

    fn stream() -> StreamParams {
        StreamParams {
            width: 64,
            height: 48,
            sar: (1, 1),
            time_base: (1, 25),
            framerate: (25, 1),
            color_range: 0,
            colorspace: 1,
            color_primaries: 1,
            color_trc: 1,
            chroma_location: 1,
        }
    }

    fn jellyfin_options() -> Options {
        Options {
            preset: "veryfast".to_owned(),
            crf: 23.0,
            rc_max_rate: 2_000_000,
            rc_buffer_size: 4_000_000,
            profile: Some("high".to_owned()),
            level: Some("41".to_owned()),
            sc_threshold: 0,
            x264opts: Some("subme=0:me_range=16:rc_lookahead=10:me=hex:open_gop=0".to_owned()),
            threads: 1,
            ..Options::default()
        }
    }

    #[test]
    fn jellyfin_options_open_with_the_sei_naming_them() {
        let mut enc = H264Encoder::open(&jellyfin_options(), &stream()).expect("open");
        let (sps, pps) = enc.sps_pps();
        assert_eq!(sps.and_then(|s| s.get(1)), Some(&100), "High profile");
        assert!(pps.is_some());
        assert_eq!(
            enc.cpb(),
            CpbProperties {
                buffer_size: 4_000_000,
                max_bitrate: 2_000_000,
                avg_bitrate: 0
            }
        );
        let (y, c) = (vec![16u8; 64 * 48], vec![128u8; 32 * 24]);
        let mut packets = Vec::new();
        for pts in 0..10 {
            let frame = Frame {
                planes: [&y, &c, &c],
                strides: [64, 32, 32],
                pts,
                key: pts == 0,
            };
            packets.extend(enc.encode(Some(&frame)).expect("encode"));
        }
        while let Some(p) = enc.encode(None).expect("drain") {
            packets.push(p);
        }
        assert_eq!(packets.len(), 10);
        let first = String::from_utf8_lossy(&packets[0].data).into_owned();
        assert!(first.contains("x264 - core 165"), "the SEI leads the first packet");
        assert!(first.contains("subme=0") && first.contains("scenecut=0") && first.contains("vbv_maxrate=2000"));
        assert!(packets[0].key);
        assert!(!String::from_utf8_lossy(&packets[1].data).contains("x264 - core"));
    }

    #[test]
    fn bad_options_are_refused_like_ffmpeg() {
        let bad_preset = Options {
            preset: "warp".to_owned(),
            ..jellyfin_options()
        };
        assert!(matches!(
            H264Encoder::open(&bad_preset, &stream()),
            Err(EncodeError::Option(_))
        ));
        let bad_opt = Options {
            x264opts: Some("no_such_thing=1".to_owned()),
            ..jellyfin_options()
        };
        assert!(matches!(
            H264Encoder::open(&bad_opt, &stream()),
            Err(EncodeError::Option(_))
        ));
    }

    #[test]
    fn annexb_units_split_three_and_four_byte_start_codes() {
        let data = [0, 0, 0, 1, 0x67, 1, 2, 0, 0, 1, 0x68, 3];
        assert_eq!(annexb_units(&data), vec![&[0x67, 1, 2][..], &[0x68, 3][..]]);
    }
}
