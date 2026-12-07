// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2001, 2002, 2003 Fabrice Bellard
// Copyright (c) Stratos Contributors. Modified: ported to Rust, strict 420 progressive subset, 2026-11-05.
// Derived from: ffmpeg/libavformat/yuv4mpegdec.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/yuv4mpegenc.c @ 1041abdc962f
// Derived from: ffmpeg/libavutil/imgutils.c @ 1041abdc962f
//! The YUV4MPEG2 (`.y4m`) stream header (VID-01): read strictly, written like FFmpeg's `yuv4mpegpipe` muxer.
//!
//! Only the subset whose result is proven against the reference is accepted: progressive (`Ip`), 8-bit 4:2:0 sited at
//! the centre (`C420jpeg` or `C420`), an optional `XYSCSS=` tag and `XCOLORRANGE=LIMITED|FULL`. Every other header is
//! `Unsupported` (the caller leaves the command to the fallback); a header that is not well formed is `Malformed`.
//! The header is file data (security.md): its length, every number and the frame size are checked.

use super::scale::{MAX_DIMENSION, yuv420_frame_len};
use std::fmt;

/// The stream magic.
const MAGIC: &str = "YUV4MPEG2";

/// The frame marker this subset accepts (a frame header without parameters).
pub const FRAME_MARKER: &[u8] = b"FRAME\n";

/// libavformat's `MAX_YUV4_HEADER`: the reference refuses a longer stream header.
pub const MAX_HEADER: usize = 128;

/// Why a header is not used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Y4mError {
    /// Not a YUV4MPEG2 header, or a number or field that does not parse (offset of the header, short reason).
    Malformed(&'static str),
    /// Well formed but outside the proven subset.
    Unsupported(&'static str),
}

impl fmt::Display for Y4mError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Malformed(why) => write!(f, "malformed y4m header at offset 0: {why}"),
            Self::Unsupported(why) => write!(f, "y4m header outside the served subset: {why}"),
        }
    }
}

impl std::error::Error for Y4mError {}

/// The colour range tag, echoed on output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorRange {
    /// No tag.
    Unspecified,
    /// `XCOLORRANGE=LIMITED`.
    Limited,
    /// `XCOLORRANGE=FULL`.
    Full,
}

/// A parsed header of the subset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Y4mHeader {
    /// Width in pixels (1..=[`MAX_DIMENSION`]).
    pub width: u32,
    /// Height in pixels (1..=[`MAX_DIMENSION`]).
    pub height: u32,
    /// Frame rate, reduced (both positive).
    pub rate: (u32, u32),
    /// Pixel aspect as written (`0:0` unknown).
    pub aspect: (u32, u32),
    /// The colour range tag.
    pub range: ColorRange,
    /// Bytes of the header line including its newline.
    pub header_len: usize,
    /// Bytes of one frame's samples (without [`FRAME_MARKER`]).
    pub frame_len: usize,
}

fn gcd(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

/// `a:b` reduced; `None` when a part does not fit in 31 bits after reduction (the reference would approximate).
pub fn reduce(a: u64, b: u64) -> Option<(u32, u32)> {
    let g = gcd(a, b).max(1);
    let (a, b) = (a / g, b / g);
    let limit = u64::from(u32::MAX >> 1);
    if a > limit || b > limit {
        return None;
    }
    Some((u32::try_from(a).ok()?, u32::try_from(b).ok()?))
}

/// A decimal number of at most 9 digits (the reference reads `%d`; longer numbers are refused, not wrapped).
fn number(s: &str) -> Result<u32, Y4mError> {
    if s.is_empty() || s.len() > 9 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return Err(Y4mError::Malformed("a number that does not parse"));
    }
    s.parse()
        .map_err(|_| Y4mError::Malformed("a number that does not parse"))
}

fn pair(s: &str) -> Result<(u32, u32), Y4mError> {
    let (a, b) = s.split_once(':').ok_or(Y4mError::Malformed("a ratio without ':'"))?;
    Ok((number(a)?, number(b)?))
}

/// Parses the stream header at the start of `data` (at least the header line; more is ignored).
pub fn parse_header(data: &[u8]) -> Result<Y4mHeader, Y4mError> {
    let window = data.get(..data.len().min(MAX_HEADER)).unwrap_or(&[]);
    let end = window
        .iter()
        .position(|&b| b == b'\n')
        .ok_or(Y4mError::Malformed("no header line within 128 bytes"))?;
    let line = std::str::from_utf8(window.get(..end).unwrap_or(&[])).map_err(|_| Y4mError::Malformed("not ASCII"))?;
    let mut tokens = line.split(' ');
    if tokens.next() != Some(MAGIC) {
        return Err(Y4mError::Malformed("no YUV4MPEG2 magic"));
    }
    let (mut width, mut height, mut rate, mut aspect) = (None, None, None, None);
    let (mut interlace, mut colorspace, mut range) = (None, None, ColorRange::Unspecified);
    for token in tokens {
        let mut chars = token.chars();
        let key = chars.next().ok_or(Y4mError::Unsupported("an empty field"))?;
        let value = chars.as_str();
        let seen = match key {
            'W' => width.replace(number(value)?).is_some(),
            'H' => height.replace(number(value)?).is_some(),
            'F' => rate.replace(pair(value)?).is_some(),
            'A' => aspect.replace(pair(value)?).is_some(),
            'I' => interlace.replace(value).is_some(),
            'C' => colorspace.replace(value).is_some(),
            'X' => {
                match value {
                    v if v.starts_with("YSCSS=") => {}
                    "COLORRANGE=LIMITED" if range == ColorRange::Unspecified => range = ColorRange::Limited,
                    "COLORRANGE=FULL" if range == ColorRange::Unspecified => range = ColorRange::Full,
                    _ => return Err(Y4mError::Unsupported("an X tag")),
                }
                false
            }
            _ => return Err(Y4mError::Unsupported("an unknown field")),
        };
        if seen {
            return Err(Y4mError::Unsupported("a field given twice"));
        }
    }
    let (Some(width), Some(height)) = (width, height) else {
        return Err(Y4mError::Malformed("no width or height"));
    };
    if width == 0 || height == 0 || width > MAX_DIMENSION || height > MAX_DIMENSION {
        return Err(Y4mError::Unsupported("a size outside the scaler's limits"));
    }
    if interlace != Some("p") {
        return Err(Y4mError::Unsupported("not progressive"));
    }
    if !matches!(colorspace, Some("420jpeg" | "420")) {
        return Err(Y4mError::Unsupported("not 4:2:0 sited at the centre"));
    }
    let (rn, rd) = rate.ok_or(Y4mError::Unsupported("no frame rate"))?;
    if rn == 0 || rd == 0 {
        return Err(Y4mError::Unsupported("an unknown frame rate"));
    }
    let rate = reduce(u64::from(rn), u64::from(rd)).ok_or(Y4mError::Unsupported("a frame rate out of range"))?;
    let aspect = aspect.ok_or(Y4mError::Unsupported("no pixel aspect"))?;
    if aspect.0 != 0 && aspect.1 == 0 {
        return Err(Y4mError::Unsupported("a pixel aspect with denominator 0"));
    }
    let frame_len = yuv420_frame_len(width, height).ok_or(Y4mError::Unsupported("a frame too large"))?;
    Ok(Y4mHeader {
        width,
        height,
        rate,
        aspect,
        range,
        header_len: end + 1,
        frame_len,
    })
}

/// libavutil's `av_image_check_sar` for a non-zero aspect: the codec layer (decoder and encoder open) drops an aspect
/// that would scale a dimension of the picture to 0 ("ignoring invalid SAR").
fn sar_valid(w: u32, h: u32, (n, d): (u32, u32)) -> bool {
    if d == 0 {
        return false;
    }
    if n == d {
        return true;
    }
    let scaled = if n < d {
        u64::from(w) * u64::from(n) / u64::from(d)
    } else {
        u64::from(h) * u64::from(d) / u64::from(n)
    };
    scaled > 0
}

impl Y4mHeader {
    /// The pixel aspect after `scale` to `w`x`h` (`vf_scale`: `in_sar * (h * in_w) / (w * in_h)`, reduced), as the
    /// muxer writes it (`0:0` when unknown or dropped as invalid on either side). `None` when the reference would
    /// approximate it.
    pub fn scaled_aspect(&self, w: u32, h: u32) -> Option<(u32, u32)> {
        let (n, d) = self.aspect;
        if n == 0 || !sar_valid(self.width, self.height, self.aspect) {
            return Some((0, 0));
        }
        let num = u64::from(h)
            .checked_mul(u64::from(self.width))?
            .checked_mul(u64::from(n))?;
        let den = u64::from(w)
            .checked_mul(u64::from(self.height))?
            .checked_mul(u64::from(d))?;
        let out = reduce(num, den)?;
        Some(if sar_valid(w, h, out) { out } else { (0, 0) })
    }

    /// The header the reference writes for frames of `w`x`h` with pixel aspect `aspect`.
    pub fn output_line(&self, w: u32, h: u32, aspect: (u32, u32)) -> String {
        let range = match self.range {
            ColorRange::Unspecified => "",
            ColorRange::Limited => " XCOLORRANGE=LIMITED",
            ColorRange::Full => " XCOLORRANGE=FULL",
        };
        format!(
            "{MAGIC} W{w} H{h} F{}:{} Ip A{}:{} C420jpeg XYSCSS=420JPEG{range}\n",
            self.rate.0, self.rate.1, aspect.0, aspect.1
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_header_reads_the_reference_header() {
        let h = parse_header(b"YUV4MPEG2 W320 H240 F50:2 Ip A1:1 C420jpeg XYSCSS=420JPEG\nFRAME\n").unwrap();
        assert_eq!((h.width, h.height, h.rate, h.aspect), (320, 240, (25, 1), (1, 1)));
        assert_eq!(h.header_len, 58);
        assert_eq!(h.frame_len, 320 * 240 * 3 / 2);
        assert_eq!(h.scaled_aspect(100, 150), Some((2, 1)));
        assert_eq!(
            h.output_line(100, 150, (2, 1)),
            "YUV4MPEG2 W100 H150 F25:1 Ip A2:1 C420jpeg XYSCSS=420JPEG\n"
        );
    }

    #[test]
    fn parse_header_odd_size_rounds_chroma_up() {
        let h = parse_header(b"YUV4MPEG2 W3 H5 F25:1 Ip A0:0 C420\n").unwrap();
        assert_eq!(h.frame_len, 15 + 2 * 2 * 3);
        assert_eq!(h.scaled_aspect(7, 9), Some((0, 0)));
    }

    #[test]
    fn scaled_aspect_drops_what_av_image_check_sar_refuses() {
        let h = parse_header(b"YUV4MPEG2 W64 H48 F25:1 Ip A1:1 C420\n").unwrap();
        assert_eq!(h.scaled_aspect(1, 1), Some((0, 0)));
        assert_eq!(h.scaled_aspect(1, 48), Some((0, 0)));
        assert_eq!(h.scaled_aspect(64, 1), Some((1, 48)));
        assert_eq!(h.scaled_aspect(32, 48), Some((2, 1)));
        let thin = parse_header(b"YUV4MPEG2 W1 H1 F25:1 Ip A1:100 C420\n").unwrap();
        assert_eq!(thin.scaled_aspect(10, 1), Some((0, 0)));
    }

    #[test]
    fn parse_header_refuses_what_is_not_proven() {
        for header in [
            &b"YUV4MPEG2 W320 H240 F25:1 It A1:1 C420jpeg\n"[..],
            b"YUV4MPEG2 W320 H240 F25:1 Ip A1:1 C420mpeg2\n",
            b"YUV4MPEG2 W320 H240 F25:1 Ip A1:1 C444\n",
            b"YUV4MPEG2 W320 H240 F25:1 Ip A1:1\n",
            b"YUV4MPEG2 W320 H240 F0:1 Ip A1:1 C420\n",
            b"YUV4MPEG2 W320 H240 F25:1 Ip A1:1 C420 XFOO=1\n",
            b"YUV4MPEG2 W0 H240 F25:1 Ip A1:1 C420\n",
            b"YUV4MPEG2 W16385 H240 F25:1 Ip A1:1 C420\n",
            b"YUV4MPEG2 W320 W320 H240 F25:1 Ip A1:1 C420\n",
        ] {
            assert!(
                matches!(parse_header(header), Err(Y4mError::Unsupported(_))),
                "{header:?}"
            );
        }
    }

    #[test]
    fn parse_header_refuses_malformed_headers() {
        for header in [
            &b"YUV4MPEG W320 H240\n"[..],
            b"YUV4MPEG2 W320 H240 F25:1 Ip A1:1 C420",
            b"YUV4MPEG2 W99999999999 H240 F25:1 Ip A1:1 C420\n",
            b"YUV4MPEG2 W-1 H240 F25:1 Ip A1:1 C420\n",
            b"YUV4MPEG2 W320 H240 F25 Ip A1:1 C420\n",
            b"",
        ] {
            assert!(
                matches!(parse_header(header), Err(Y4mError::Malformed(_))),
                "{header:?}"
            );
        }
    }
}
