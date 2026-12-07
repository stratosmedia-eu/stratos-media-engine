// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2002-2006 Michael Niedermayer <michaelni@gmx.at>
// Copyright (c) 2006 Oded Shimon <ods15@ods15.dyndns.org>
// Copyright (c) 2007 Bobby Bingham
// Copyright (c) Stratos Contributors. Modified: the expression subset of the scale filter ported to Rust, 2026-11-06.
// Derived from: ffmpeg/libavutil/eval.c @ 1041abdc962f
// Derived from: ffmpeg/libavfilter/vf_scale.c @ 1041abdc962f
// Derived from: ffmpeg/libavfilter/scale_eval.c @ 1041abdc962f

//! The output size of FFmpeg's `scale` filter (VID-02b): its `w` and `h` options, evaluated the way `vf_scale.c`
//! does (`w`, then `h` with `ow` known, then `w` again; a result of zero keeps the input's size; a negative one keeps
//! the aspect ratio, `ff_scale_adjust_dimensions`), with the subset of `libavutil/eval.c` Jellyfin's expressions use:
//! numbers, the variables `iw` `ih` `in_w` `in_h` `ow` `oh` `out_w` `out_h` `a` `sar` `dar` `hsub` `vsub` `ohsub`
//! `ovsub`, the operators `+ - * /` with unary signs, parentheses, and the functions `trunc`, `floor`, `ceil`, `round`,
//! `min`, `max`. `force_original_aspect_ratio` and `force_divisible_by` (Stratos's box, VID-03) are applied as
//! `ff_scale_adjust_dimensions` does. Anything else (flags, other options and functions, SI suffixes) is refused, so
//! the command falls back.
//!
//! The text comes from the command line, not a media file; it is still bounded: at most [`MAX_EXPR_LEN`] bytes and
//! [`MAX_DEPTH`] levels of nesting.

/// Longest expression accepted: Jellyfin's longest is about 120 bytes.
pub const MAX_EXPR_LEN: usize = 1024;

/// Deepest nesting of parentheses and functions accepted (the parser recurses once per level).
pub const MAX_DEPTH: usize = 32;

/// The variables of `vf_scale.c` this port knows, in its `var_names` order (`strmatch` takes the first that matches).
const VARIABLES: [(&str, Var); 15] = [
    ("in_w", Var::InW),
    ("iw", Var::InW),
    ("in_h", Var::InH),
    ("ih", Var::InH),
    ("out_w", Var::OutW),
    ("ow", Var::OutW),
    ("out_h", Var::OutH),
    ("oh", Var::OutH),
    ("a", Var::A),
    ("sar", Var::Sar),
    ("dar", Var::Dar),
    ("hsub", Var::Hsub),
    ("vsub", Var::Vsub),
    ("ohsub", Var::Ohsub),
    ("ovsub", Var::Ovsub),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Var {
    InW,
    InH,
    OutW,
    OutH,
    A,
    Sar,
    Dar,
    Hsub,
    Vsub,
    Ohsub,
    Ovsub,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Func1 {
    Trunc,
    Floor,
    Ceil,
    Round,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Func2 {
    Min,
    Max,
}

#[derive(Debug, Clone, PartialEq)]
enum Kind {
    Value,
    Const(Var),
    Func1(Func1, Box<Node>),
    Func2(Func2, Box<Node>, Box<Node>),
    Mul(Box<Node>, Box<Node>),
    Div(Box<Node>, Box<Node>),
    Add(Box<Node>, Box<Node>),
}

/// One node of `AVExpr`: its kind and its `value`, the factor every result is multiplied by (the number itself for a
/// constant, the sign for anything else).
#[derive(Debug, Clone, PartialEq)]
struct Node {
    value: f64,
    kind: Kind,
}

/// The values of the variables for one evaluation.
#[derive(Debug, Clone, Copy)]
struct Values {
    in_w: f64,
    in_h: f64,
    out_w: f64,
    out_h: f64,
    a: f64,
    sar: f64,
    dar: f64,
}

impl Values {
    fn get(&self, var: Var) -> f64 {
        match var {
            Var::InW => self.in_w,
            Var::InH => self.in_h,
            Var::OutW => self.out_w,
            Var::OutH => self.out_h,
            Var::A => self.a,
            Var::Sar => self.sar,
            Var::Dar => self.dar,
            // yuv420p in and out: chroma is subsampled by two both ways.
            Var::Hsub | Var::Vsub | Var::Ohsub | Var::Ovsub => 2.0,
        }
    }
}

impl Node {
    /// `eval_expr` of `eval.c` for the node kinds above.
    fn eval(&self, v: &Values) -> f64 {
        let r = match &self.kind {
            Kind::Value => return self.value,
            Kind::Const(var) => v.get(*var),
            Kind::Func1(f, x) => {
                let x = x.eval(v);
                match f {
                    Func1::Trunc => x.trunc(),
                    Func1::Floor => x.floor(),
                    Func1::Ceil => x.ceil(),
                    Func1::Round => x.round(),
                }
            }
            Kind::Func2(f, x, y) => {
                let (d, d2) = (x.eval(v), y.eval(v));
                match f {
                    Func2::Max => {
                        if d > d2 {
                            d
                        } else {
                            d2
                        }
                    }
                    Func2::Min => {
                        if d < d2 {
                            d
                        } else {
                            d2
                        }
                    }
                }
            }
            Kind::Mul(x, y) => x.eval(v) * y.eval(v),
            Kind::Div(x, y) => {
                let (d, d2) = (x.eval(v), y.eval(v));
                if d2 != 0.0 { d / d2 } else { d * f64::INFINITY }
            }
            Kind::Add(x, y) => x.eval(v) + y.eval(v),
        };
        self.value * r
    }
}

/// Why a `scale` filter is not served.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Refused(pub &'static str);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for Refused {}

/// The recursive-descent parser of `eval.c` (`parse_subexpr`, `parse_term`, `parse_factor`, `parse_primary`) over a
/// text without white space.
struct Parser<'a> {
    s: &'a [u8],
    at: usize,
    depth: usize,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<u8> {
        self.s.get(self.at).copied()
    }

    fn rest(&self) -> &'a [u8] {
        self.s.get(self.at..).unwrap_or_default()
    }

    /// `parse_subexpr`: terms joined by `+` and `-` (the sign belongs to the next term's factor).
    fn subexpr(&mut self) -> Result<Node, Refused> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(Refused("a scale expression nested too deeply"));
        }
        let mut e0 = self.term()?;
        while matches!(self.peek(), Some(b'+' | b'-')) {
            let e1 = self.term()?;
            e0 = Node {
                value: 1.0,
                kind: Kind::Add(Box::new(e0), Box::new(e1)),
            };
        }
        self.depth -= 1;
        Ok(e0)
    }

    /// `parse_term`: factors joined by `*` and `/`.
    fn term(&mut self) -> Result<Node, Refused> {
        let mut e0 = self.factor()?;
        while let Some(c @ (b'*' | b'/')) = self.peek() {
            self.at += 1;
            let e1 = self.factor()?;
            e0 = Node {
                value: 1.0,
                kind: if c == b'*' {
                    Kind::Mul(Box::new(e0), Box::new(e1))
                } else {
                    Kind::Div(Box::new(e0), Box::new(e1))
                },
            };
        }
        Ok(e0)
    }

    /// `parse_factor` and `parse_pow` without `^` and `dB`: an optional sign, then a primary.
    fn factor(&mut self) -> Result<Node, Refused> {
        let sign: i32 = match self.peek() {
            Some(b'+') => 1,
            Some(b'-') => -1,
            _ => 0,
        };
        if sign != 0 {
            self.at += 1;
        }
        let mut e = self.primary()?;
        if self.peek() == Some(b'^') {
            return Err(Refused("a power in a scale expression"));
        }
        e.value *= f64::from(sign | 1);
        Ok(e)
    }

    /// `parse_primary`: a number, a variable, or a function call.
    fn primary(&mut self) -> Result<Node, Refused> {
        if let Some(number) = self.number()? {
            return Ok(Node {
                value: number,
                kind: Kind::Value,
            });
        }
        let rest = self.rest();
        if let Some(&(name, var)) = VARIABLES.iter().find(|(name, _)| strmatch(rest, name)) {
            self.at += name.len();
            return Ok(Node {
                value: 1.0,
                kind: Kind::Const(var),
            });
        }
        let open = rest
            .iter()
            .position(|&c| c == b'(')
            .ok_or(Refused("an unknown name in a scale expression"))?;
        let name = rest.get(..open).unwrap_or_default();
        self.at += open + 1;
        let kind = match name {
            b"" => {
                let inner = self.subexpr()?;
                self.expect(b')')?;
                return Ok(inner);
            }
            b"trunc" | b"floor" | b"ceil" | b"round" => {
                let f = match name {
                    b"trunc" => Func1::Trunc,
                    b"floor" => Func1::Floor,
                    b"ceil" => Func1::Ceil,
                    _ => Func1::Round,
                };
                let x = self.subexpr()?;
                self.expect(b')')?;
                Kind::Func1(f, Box::new(x))
            }
            b"min" | b"max" => {
                let f = if name == b"min" { Func2::Min } else { Func2::Max };
                let x = self.subexpr()?;
                self.expect(b',')?;
                let y = self.subexpr()?;
                self.expect(b')')?;
                Kind::Func2(f, Box::new(x), Box::new(y))
            }
            _ => return Err(Refused("a function the engine does not evaluate in a scale expression")),
        };
        Ok(Node { value: 1.0, kind })
    }

    fn expect(&mut self, c: u8) -> Result<(), Refused> {
        if self.peek() == Some(c) {
            self.at += 1;
            Ok(())
        } else {
            Err(Refused("a malformed scale expression"))
        }
    }

    /// A plain decimal number (`av_strtod` without its SI suffixes, hexadecimal and named values, which are refused).
    fn number(&mut self) -> Result<Option<f64>, Refused> {
        let rest = self.rest();
        let digits = rest.iter().take_while(|c| c.is_ascii_digit() || **c == b'.').count();
        if digits == 0 {
            return Ok(None);
        }
        let mut end = digits;
        if matches!(rest.get(end), Some(b'e' | b'E'))
            && let Some(next) = rest.get(end + 1)
            && (next.is_ascii_digit()
                || ((*next == b'+' || *next == b'-') && rest.get(end + 2).is_some_and(u8::is_ascii_digit)))
        {
            end += 2;
            end += rest
                .get(end..)
                .unwrap_or_default()
                .iter()
                .take_while(|c| c.is_ascii_digit())
                .count();
        }
        if rest
            .get(end)
            .is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_' || *c == b'.')
        {
            return Err(Refused("a number with a suffix in a scale expression"));
        }
        let text =
            std::str::from_utf8(rest.get(..end).unwrap_or_default()).map_err(|_| Refused("a malformed number"))?;
        let value: f64 = text
            .parse()
            .map_err(|_| Refused("a malformed number in a scale expression"))?;
        self.at += end;
        Ok(Some(value))
    }
}

/// `strmatch` of `eval.c`: `name` is a prefix of `s` and is not followed by a letter, digit or `_`.
fn strmatch(s: &[u8], name: &str) -> bool {
    s.starts_with(name.as_bytes())
        && !s
            .get(name.len())
            .is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_')
}

/// A parsed expression.
#[derive(Debug, Clone, PartialEq)]
pub struct Expr(Node);

impl Expr {
    /// `av_expr_parse` with the scale filter's variables: white space is dropped first.
    ///
    /// # Errors
    ///
    /// [`Refused`] for text the subset does not cover.
    pub fn parse(text: &str) -> Result<Self, Refused> {
        if text.len() > MAX_EXPR_LEN {
            return Err(Refused("a scale expression that is too long"));
        }
        let compact: Vec<u8> = text.bytes().filter(|c| !c.is_ascii_whitespace()).collect();
        let mut parser = Parser {
            s: &compact,
            at: 0,
            depth: 0,
        };
        let node = parser.subexpr()?;
        if parser.at != compact.len() {
            return Err(Refused("a scale expression with trailing text"));
        }
        Ok(Self(node))
    }
}

/// The size options of a `scale` filter.
#[derive(Debug, Clone, PartialEq)]
pub struct ScaleSize {
    w: Expr,
    h: Expr,
    /// `force_original_aspect_ratio`: 0 disable, 1 decrease, 2 increase.
    force_oar: u8,
    /// `force_divisible_by` (1 to 256).
    divisible_by: i64,
}

impl ScaleSize {
    /// The arguments of a `scale` filter as the graph parser hands them over (the text after `scale=`, one escape
    /// level removed): `W:H` or `w=W:h=H` (also `width`/`height`), `force_original_aspect_ratio` and
    /// `force_divisible_by`. `-1`, `-2`, ... keep the aspect ratio. Any other option is refused.
    ///
    /// # Errors
    ///
    /// [`Refused`] for other options, or expressions outside the subset.
    pub fn parse(args: &str) -> Result<Self, Refused> {
        Self::from_options(&crate::video::filter_text::parse_options(args)?)
    }

    /// The options of a `scale` filter, as [`crate::video::filter_text`] reads them.
    ///
    /// # Errors
    ///
    /// [`Refused`] for other options, or values outside what the engine reads.
    pub fn from_options(options: &[(Option<String>, String)]) -> Result<Self, Refused> {
        let mut w = None;
        let mut h = None;
        let mut force_oar = None;
        let mut divisible_by = None;
        for (index, (key, value)) in options.iter().enumerate() {
            let key = match key.as_deref() {
                Some(key) => key,
                // The filter's shorthand order: `w`, then `h` (`width`/`height` share their fields).
                None => match index {
                    0 => "w",
                    1 => "h",
                    _ => return Err(Refused("a positional scale option other than the size")),
                },
            };
            match key {
                "w" | "width" | "h" | "height" => {
                    let slot = if key.starts_with('w') { &mut w } else { &mut h };
                    if slot.replace(Expr::parse(value)?).is_some() {
                        return Err(Refused("a scale size given twice"));
                    }
                }
                "force_original_aspect_ratio" => {
                    let v = match value.as_str() {
                        "disable" | "0" => 0,
                        "decrease" | "1" => 1,
                        "increase" | "2" => 2,
                        _ => return Err(Refused("a force_original_aspect_ratio the engine does not read")),
                    };
                    if force_oar.replace(v).is_some() {
                        return Err(Refused("force_original_aspect_ratio given twice"));
                    }
                }
                "force_divisible_by" => {
                    let v = value
                        .parse::<i64>()
                        .ok()
                        .filter(|v| (1..=256).contains(v) && value.bytes().all(|b| b.is_ascii_digit()))
                        .ok_or(Refused("a force_divisible_by the engine does not read"))?;
                    if divisible_by.replace(v).is_some() {
                        return Err(Refused("force_divisible_by given twice"));
                    }
                }
                _ => return Err(Refused("a scale option other than the size")),
            }
        }
        // `vf_scale.c`'s defaults: "iw" and "ih", no forced aspect ratio, divisible by 1.
        let w = w.map_or_else(|| Expr::parse("iw"), Ok)?;
        let h = h.map_or_else(|| Expr::parse("ih"), Ok)?;
        Ok(Self {
            w,
            h,
            force_oar: force_oar.unwrap_or(0),
            divisible_by: divisible_by.unwrap_or(1),
        })
    }

    /// The output size for an input of `in_w` × `in_h` with sample aspect ratio `sar` (`None` or a zero numerator:
    /// unknown, taken as 1): `scale_eval_dimensions` of `vf_scale.c`, then `ff_scale_adjust_dimensions` without
    /// `reset_sar`.
    ///
    /// # Errors
    ///
    /// [`Refused`] when an expression gives NaN, a value outside `int`, or a size that is not positive.
    pub fn dimensions(&self, in_w: u32, in_h: u32, sar: Option<(i32, i32)>) -> Result<(u32, u32), Refused> {
        if in_w == 0 || in_h == 0 {
            return Err(Refused("an input without a size"));
        }
        let a = f64::from(in_w) / f64::from(in_h);
        let sar = match sar {
            Some((num, den)) if num != 0 && den != 0 => f64::from(num) / f64::from(den),
            _ => 1.0,
        };
        let mut v = Values {
            in_w: f64::from(in_w),
            in_h: f64::from(in_h),
            out_w: f64::NAN,
            out_h: f64::NAN,
            a,
            sar,
            dar: a * sar,
        };
        // `(int) res == 0 ? in : (int) res`; a value C cannot convert is refused rather than guessed.
        let to_int = |res: f64, fallback: u32| -> Result<i64, Refused> {
            if res.is_nan() {
                return Err(Refused("a scale expression that is not a number"));
            }
            let t = res.trunc();
            if !(f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(&t) {
                return Err(Refused("a scale size outside int"));
            }
            let i = t as i64; // in range: checked above
            Ok(if i == 0 { i64::from(fallback) } else { i })
        };
        let w0 = to_int(self.w.0.eval(&v), in_w)?;
        v.out_w = w0 as f64;
        let h = to_int(self.h.0.eval(&v), in_h)?;
        v.out_h = h as f64;
        let w = to_int(self.w.0.eval(&v), in_w)?;
        adjust_dimensions(in_w, in_h, w, h, self.force_oar, self.divisible_by)
    }
}

/// `ff_scale_adjust_dimensions` with `w_adj` 1 (no `reset_sar`).
fn adjust_dimensions(
    in_w: u32,
    in_h: u32,
    mut w: i64,
    mut h: i64,
    force_oar: u8,
    divisible_by: i64,
) -> Result<(u32, u32), Refused> {
    let factor_w = if w < -1 { -w } else { 1 };
    let factor_h = if h < -1 { -h } else { 1 };
    if w < 0 && h < 0 {
        w = i64::from(in_w);
        h = i64::from(in_h);
    }
    let (iw, ih) = (i64::from(in_w), i64::from(in_h));
    if w < 0 {
        w = rescale(h, iw, ih * factor_w)? * factor_w;
    }
    if h < 0 {
        h = rescale(w, ih, iw * factor_h)? * factor_h;
    }
    // The forced aspect ratio may overwrite the sizes above; including the divisor rounds to its nearest multiple.
    if force_oar != 0 {
        let tmp_w = rescale(h, iw, ih * divisible_by)? * divisible_by;
        let tmp_h = rescale(w, ih, iw * divisible_by)? * divisible_by;
        if force_oar == 1 {
            w = tmp_w.min(w);
            h = tmp_h.min(h);
            if divisible_by > 1 {
                w = w / divisible_by * divisible_by;
                h = h / divisible_by * divisible_by;
            }
        } else {
            w = tmp_w.max(w);
            h = tmp_h.max(h);
            if divisible_by > 1 {
                w = (w + divisible_by - 1) / divisible_by * divisible_by;
                h = (h + divisible_by - 1) / divisible_by * divisible_by;
            }
        }
    }
    match (u32::try_from(w), u32::try_from(h)) {
        (Ok(w), Ok(h)) if w > 0 && h > 0 && i32::try_from(w).is_ok() && i32::try_from(h).is_ok() => Ok((w, h)),
        _ => Err(Refused("a scale size that is not positive")),
    }
}

/// `av_rescale(a, b, c)`: `a * b / c` rounded to nearest, halves away from zero.
fn rescale(a: i64, b: i64, c: i64) -> Result<i64, Refused> {
    if c <= 0 {
        return Err(Refused("a scale size that cannot be computed"));
    }
    let n = i128::from(a) * i128::from(b);
    let half = i128::from(c) / 2;
    let r = if n >= 0 {
        (n + half) / i128::from(c)
    } else {
        -((-n + half) / i128::from(c))
    };
    i64::try_from(r).map_err(|_| Refused("a scale size outside int"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dims(args: &str, w: u32, h: u32) -> Result<(u32, u32), Refused> {
        ScaleSize::parse(args)?.dimensions(w, h, Some((1, 1)))
    }

    #[test]
    fn dimensions_plain_numbers_and_zero_keep_the_input() {
        assert_eq!(dims("640:360", 1920, 1080), Ok((640, 360)));
        assert_eq!(dims("w=1280:h=720", 1920, 1080), Ok((1280, 720)));
        assert_eq!(dims("0:0", 854, 480), Ok((854, 480)));
    }

    #[test]
    fn dimensions_negative_values_keep_the_aspect_ratio() {
        assert_eq!(dims("-2:720", 1920, 1080), Ok((1280, 720)));
        assert_eq!(dims("-1:480", 1920, 1080), Ok((853, 480)));
        assert_eq!(dims("-2:480", 1920, 1080), Ok((854, 480)));
        assert_eq!(dims("640:-2", 1920, 800), Ok((640, 266)));
    }

    #[test]
    fn dimensions_jellyfins_max_width_expression() {
        let max_w = r"trunc(min(max(iw\,ih*a)\,1280)/2)*2:trunc(ow/a/2)*2";
        assert_eq!(dims(max_w, 1920, 1080), Ok((1280, 720)));
        assert_eq!(dims(max_w, 640, 360), Ok((640, 360)));
        assert_eq!(dims(max_w, 1920, 800), Ok((1280, 532)));
    }

    #[test]
    fn dimensions_jellyfins_max_box_expression() {
        let max_box =
            r"trunc(min(max(iw\,ih*a)\,min(1280\,720*a))/2)*2:trunc(min(max(iw/a\,ih)\,min(1280/a\,720))/2)*2";
        assert_eq!(dims(max_box, 1920, 1080), Ok((1280, 720)));
        assert_eq!(dims(max_box, 1440, 1080), Ok((960, 720)));
        assert_eq!(dims(max_box, 854, 480), Ok((854, 480)));
    }

    #[test]
    fn dimensions_jellyfins_fixed_size_expression() {
        assert_eq!(dims("trunc(1280/2)*2:trunc(721/2)*2", 1920, 1080), Ok((1280, 720)));
        assert_eq!(dims("1280:trunc(1280/a/2)*2", 1920, 800), Ok((1280, 532)));
    }

    #[test]
    fn expr_eval_follows_evals_operator_rules() {
        let v = Values {
            in_w: 10.0,
            in_h: 4.0,
            out_w: f64::NAN,
            out_h: f64::NAN,
            a: 2.5,
            sar: 1.0,
            dar: 2.5,
        };
        let e = |t: &str| Expr::parse(t).map(|e| e.0.eval(&v));
        assert_eq!(e("1+2*3"), Ok(7.0));
        assert_eq!(e("-iw/4"), Ok(-2.5));
        assert_eq!(e("10-2-3"), Ok(5.0));
        assert_eq!(e("1/0"), Ok(f64::INFINITY));
        assert_eq!(e("trunc(-2.5)"), Ok(-2.0));
        assert_eq!(e("max(1, 3) + min(ih, 2)"), Ok(5.0));
        assert_eq!(e("2e1"), Ok(20.0));
        assert!(e("ow").is_ok_and(f64::is_nan));
    }

    #[test]
    fn parse_refuses_what_the_subset_lacks() {
        for bad in [
            "1k",
            "pow(2,3)",
            "2^3",
            "iw*",
            "(1",
            "foo",
            "0x10",
            "if(1,2,3)",
            &"(".repeat(40),
        ] {
            assert!(Expr::parse(bad).is_err(), "{bad}");
        }
        assert!(ScaleSize::parse("640:360:flags=bicubic").is_err());
        assert!(ScaleSize::parse("w=640:force_original_aspect_ratio=fill").is_err());
        assert!(ScaleSize::parse("w=640:force_divisible_by=0").is_err());
        assert!(ScaleSize::parse("640:360:bicubic").is_err());
        assert!(ScaleSize::parse("w=640:360").is_err());
    }

    #[test]
    fn dimensions_refuses_nan_huge_and_empty_sizes() {
        assert!(dims("640:oh", 1920, 1080).is_err(), "oh is NaN while h is evaluated");
        assert!(dims("1e12:360", 1920, 1080).is_err());
        assert!(dims("640:-360", 1920, 1080).is_ok());
        assert!(ScaleSize::parse("640:360").is_ok_and(|s| s.dimensions(0, 1080, None).is_err()));
    }

    #[test]
    fn dimensions_stratos_box_forces_the_aspect_ratio_and_divisor() {
        let boxed = "w='min(iw,1920)':h='min(ih,1080)':force_original_aspect_ratio=decrease:force_divisible_by=2";
        assert_eq!(dims(boxed, 3840, 1600), Ok((1920, 800)));
        assert_eq!(dims(boxed, 1440, 1080), Ok((1440, 1080)));
        assert_eq!(dims(boxed, 1280, 720), Ok((1280, 720)));
        assert_eq!(
            dims(
                "w=1280:h=720:force_original_aspect_ratio=decrease:force_divisible_by=2",
                1920,
                800
            ),
            Ok((1280, 534))
        );
        assert_eq!(
            dims(
                "w=1280:h=720:force_original_aspect_ratio=increase:force_divisible_by=2",
                1920,
                800
            ),
            Ok((1728, 720))
        );
        assert_eq!(dims("w='min(iw,1280)':h='-2'", 1920, 1080), Ok((1280, 720)));
        assert_eq!(dims("w='-2':h='min(ih,720)'", 1920, 1080), Ok((1280, 720)));
    }
}
