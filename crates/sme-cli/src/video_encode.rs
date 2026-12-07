// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Jellyfin's software video line (VID-02b): `-codec:v:0 libx264` with its encoder options, `-force_key_frames` and the
//! `-vf` chain, read into an [`X264Request`]. Only the GPL build has the encoder ([`LIBX264`]); in the default build the
//! route refuses the line, so the fallback runs it.

use crate::args::Opt;
use crate::stream_spec::{StreamSpec, StreamType};
use sme_media::remux::video_transcode::{SetParams, VideoFilters};
use sme_media::video::filter_text::parse_chain;
use sme_media::video::scale_expr::ScaleSize;

/// The encoders the build has: libx264 only in the GPL build (E-01).
pub const LIBX264: bool = cfg!(feature = "gpl");

/// The presets x264 knows (`x264_preset_names`).
const PRESETS: &[&str] = &[
    "ultrafast",
    "superfast",
    "veryfast",
    "faster",
    "fast",
    "medium",
    "slow",
    "slower",
    "veryslow",
    "placebo",
];

/// What the command asks of libx264 and of the filters before it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct X264Request {
    /// `-preset` (FFmpeg's default `medium`).
    pub preset: Option<String>,
    /// `-crf`.
    pub crf: Option<f32>,
    /// `-b:v` in bits per second (libx264's average bit rate).
    pub bit_rate: Option<i64>,
    /// `-maxrate` in bits per second.
    pub maxrate: Option<i64>,
    /// `-bufsize` in bits.
    pub bufsize: Option<i64>,
    /// `-profile:v`.
    pub profile: Option<String>,
    /// `-level`.
    pub level: Option<String>,
    /// `-x264opts`.
    pub x264opts: Option<String>,
    /// `-sc_threshold`.
    pub sc_threshold: Option<i32>,
    /// `-force_key_frames expr:gte(t,n_forced*<s>)`: the `<s>`.
    pub force_key_frames: Option<f64>,
    /// `-threads` (0 is auto).
    pub threads: i32,
    /// `-vf`.
    pub filters: VideoFilters,
}

/// A stream specifier that names the (first, and only) output video stream: none, `v`, `v:0` or `0` (the maps put
/// the video first).
pub fn names_video(opt: &Opt) -> bool {
    matches!(
        opt.spec,
        None | Some(
            StreamSpec::Type(StreamType::Video) | StreamSpec::TypeIndex(StreamType::Video, 0) | StreamSpec::Index(0)
        )
    )
}

fn plain_number(t: &str) -> Option<f64> {
    let (whole, fraction) = t.split_once('.').unwrap_or((t, "0"));
    let digits = |p: &str| !p.is_empty() && p.len() <= 9 && p.bytes().all(|b| b.is_ascii_digit());
    (digits(whole) && digits(fraction)).then(|| t.parse().ok()).flatten()
}

/// A rate as FFmpeg reads an integer codec option: plain digits, or digits with `k` (×1000) or `M` (×1000000), as
/// Jellyfin writes `4000k`. Other suffixes and expressions are not read.
fn rate(text: &str) -> Option<i64> {
    let (digits, factor) = match text.as_bytes().last()? {
        b'k' => (text.get(..text.len() - 1)?, 1_000),
        b'M' => (text.get(..text.len() - 1)?, 1_000_000),
        _ => (text, 1),
    };
    if digits.is_empty() || digits.len() > 10 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits
        .parse::<i64>()
        .ok()?
        .checked_mul(factor)
        .filter(|v| (1..=2_000_000_000).contains(v))
}

/// The segment length of `expr:gte(t,n_forced*<s>)`.
pub fn force_key_frames(t: &str) -> Option<f64> {
    let s = t.strip_prefix("expr:gte(t,n_forced*")?.strip_suffix(')')?;
    plain_number(s).filter(|s| *s > 0.0)
}

/// FFmpeg's colour names for `setparams` (the values Jellyfin writes, and their synonyms).
fn colour_value(key: &str, value: &str) -> Option<i32> {
    match (key, value) {
        ("range", "tv" | "mpeg" | "limited") => Some(1),
        ("range", "pc" | "jpeg" | "full") => Some(2),
        ("color_primaries", "bt709") => Some(1),
        ("color_primaries", "bt2020") => Some(9),
        ("color_trc", "bt709") => Some(1),
        ("color_trc", "smpte2084") => Some(16),
        ("color_trc", "arib-std-b67") => Some(18),
        ("colorspace", "bt709") => Some(1),
        ("colorspace", "bt2020nc") => Some(9),
        _ => None,
    }
}

fn setparams(options: &[(Option<String>, String)]) -> Option<SetParams> {
    let mut set = SetParams::default();
    for (key, value) in options {
        let key = key.as_deref()?;
        let v = colour_value(key, value)?;
        let slot = match key {
            "range" => &mut set.range,
            "color_primaries" => &mut set.primaries,
            "color_trc" => &mut set.trc,
            "colorspace" => &mut set.space,
            _ => return None,
        };
        if slot.replace(v).is_some() {
            return None;
        }
    }
    Some(set)
}

/// The `-vf` chain of the served line: `setparams=...`, then `scale=...`, then `format=yuv420p`, each at most once and
/// in that order (any may be missing), in Jellyfin's spelling or Stratos's quoted one. `None` for any other filter or
/// order.
pub fn video_filters(chain: &str) -> Option<VideoFilters> {
    let mut filters = VideoFilters::default();
    let mut stage = 0;
    for filter in parse_chain(chain).ok()? {
        let options = filter.options.as_slice();
        let next = match filter.name.as_str() {
            "setparams" if stage < 1 => {
                filters.setparams = Some(setparams(options)?);
                1
            }
            "scale" if stage < 2 => {
                filters.scale = Some(ScaleSize::from_options(options).ok()?);
                2
            }
            "format"
                if stage < 3
                    && matches!(options, [(_, v)] if v == "yuv420p")
                    && options
                        .iter()
                        .all(|(k, _)| k.as_deref().is_none_or(|k| k == "pix_fmts")) =>
            {
                3
            }
            _ => return None,
        };
        stage = next;
    }
    Some(filters)
}

impl X264Request {
    /// Takes one output option of the line; `Ok(false)` when it is not one of the encoder's.
    ///
    /// # Errors
    ///
    /// A short reason for a value the engine does not run.
    pub fn take(&mut self, opt: &Opt, text: &str) -> Result<bool, &'static str> {
        let video = names_video(opt);
        match opt.name.as_str() {
            "preset" if video => {
                if !PRESETS.contains(&text) {
                    return Err("an x264 preset the engine does not know");
                }
                self.preset = Some(text.to_owned());
            }
            "crf" if video => {
                let crf = plain_number(text)
                    .filter(|c| *c <= 51.0)
                    .ok_or("a -crf form the engine does not read")?;
                self.crf = Some(crf as f32);
            }
            "maxrate" | "bufsize" | "b" if video => {
                let value = rate(text).ok_or("a rate form the engine does not read")?;
                let slot = match opt.name.as_str() {
                    "maxrate" => &mut self.maxrate,
                    "bufsize" => &mut self.bufsize,
                    _ => &mut self.bit_rate,
                };
                *slot = Some(value);
            }
            "profile" if video => {
                if !matches!(text, "high" | "main" | "baseline") {
                    return Err("an x264 profile the engine does not run");
                }
                self.profile = Some(text.to_owned());
            }
            "level" if video => {
                if text.is_empty() || text.len() > 4 || !text.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
                    return Err("a -level form the engine does not read");
                }
                self.level = Some(text.to_owned());
            }
            "x264opts" if video => {
                if text.is_empty() || text.len() > 1024 {
                    return Err("an -x264opts value the engine does not run");
                }
                self.x264opts = Some(text.to_owned());
            }
            "sc_threshold" if video => {
                self.sc_threshold = Some(
                    text.parse::<i32>()
                        .map_err(|_| "a -sc_threshold form the engine does not read")?,
                );
            }
            "force_key_frames" if video => {
                self.force_key_frames =
                    Some(force_key_frames(text).ok_or("a -force_key_frames the engine does not run")?);
            }
            "vf" if opt.spec.is_none() => {
                self.filters = video_filters(text).ok_or("a video filter chain the engine does not run")?;
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn force_key_frames_reads_jellyfins_expression_only() {
        assert_eq!(force_key_frames("expr:gte(t,n_forced*3)"), Some(3.0));
        assert_eq!(force_key_frames("expr:gte(t,n_forced*6.5)"), Some(6.5));
        assert_eq!(force_key_frames("expr:gte(t,n_forced*0)"), None);
        assert_eq!(force_key_frames("expr:gte(t,n*3)"), None);
        assert_eq!(force_key_frames("0,3,6"), None);
    }

    #[test]
    fn rate_reads_plain_and_k_m_suffixed_bits() {
        assert_eq!(rate("4000000"), Some(4_000_000));
        assert_eq!(rate("4000k"), Some(4_000_000));
        assert_eq!(rate("4M"), Some(4_000_000));
        assert_eq!(rate("4Mi"), None);
        assert_eq!(rate("k"), None);
        assert_eq!(rate("0"), None);
        assert_eq!(rate("3000M"), None);
        assert_eq!(rate("-1"), None);
    }

    #[test]
    fn video_filters_reads_stratos_quoted_chain() {
        let chain = r"scale=w=\'min(iw\,1280)\':h=\'-2\',format=pix_fmts=\'yuv420p\'";
        let f = video_filters(chain).expect("served");
        assert!(f.scale.is_some() && f.setparams.is_none());
        let boxed = r"scale=w=\'min(iw\,1920)\':h=\'min(ih\,1080)\':force_original_aspect_ratio=\'decrease\':force_divisible_by=\'2\',format=pix_fmts=\'yuv420p\'";
        assert!(video_filters(boxed).is_some());
        assert!(video_filters(r"format=pix_fmts=\'nv12\'").is_none());
    }

    #[test]
    fn video_filters_takes_the_served_chain_in_order() {
        let chain = r"setparams=color_primaries=bt709:color_trc=bt709:colorspace=bt709,scale=trunc(min(max(iw\,ih*a)\,1280)/2)*2:trunc(ow/a/2)*2,format=yuv420p";
        let f = video_filters(chain).expect("served");
        assert_eq!(
            f.setparams,
            Some(SetParams {
                range: None,
                primaries: Some(1),
                trc: Some(1),
                space: Some(1)
            })
        );
        assert!(f.scale.is_some());
        assert!(video_filters("format=yuv420p").is_some_and(|f| f.scale.is_none() && f.setparams.is_none()));
        assert!(video_filters("format=yuv420p,scale=640:360").is_none(), "order");
        assert!(video_filters("yadif,format=yuv420p").is_none());
        assert!(video_filters("format=nv12").is_none());
        assert!(video_filters("setparams=color_primaries=bt470bg").is_none());
    }
}
