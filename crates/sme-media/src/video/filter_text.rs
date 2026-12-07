// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2000, 2001, 2002 Fabrice Bellard
// Copyright (c) 2007 Mans Rullgard
// Copyright (c) 2005 Michael Niedermayer <michaelni@gmx.at>
// Copyright (c) 2008 Vitor Sessak
// Copyright (c) 2007 Bobby Bingham
// Copyright (c) Stratos Contributors. Modified: the reading of a one-chain filter description ported to Rust, 2026-11-06.
// Derived from: ffmpeg/libavutil/avstring.c @ 1041abdc962f
// Derived from: ffmpeg/libavutil/opt.c @ 1041abdc962f
// Derived from: ffmpeg/libavfilter/graphparser.c @ 1041abdc962f
// Derived from: ffmpeg/libavfilter/avfilter.c @ 1041abdc962f

//! How FFmpeg reads the text of a `-vf` chain (VID-03): the graph parser splits it into filters and removes one level of
//! `\` escapes and `' '` quotes (`av_get_token` with `=,;[` and `[],;`, `graphparser.c`), then each filter splits its
//! options at `:` into `key=value` pairs or positional values and removes the second level (`av_opt_get_key_value`,
//! `ff_filter_opt_parse`). Jellyfin writes `scale=trunc(min(max(iw\,ih*a)\,1280)/2)*2:...`; Stratos quotes every value
//! and escapes the quotes for the graph: `scale=w=\'min(iw\,1280)\':h=\'-2\',format=pix_fmts=\'yuv420p\'`. Both read
//! the same way here as in FFmpeg. Link labels (`[in]`), several chains (`;`) and instance names (`@`) are refused.

use crate::video::scale_expr::Refused;

/// `WHITESPACES` of `avstring.c`.
const WHITESPACES: &[u8] = b" \n\t\r";

/// Longest chain read (a filter description from a command line; Jellyfin's longest are a few hundred bytes).
const MAX_CHAIN_LEN: usize = 4096;

/// Most filters in a chain.
const MAX_FILTERS: usize = 16;

/// Most options of one filter.
const MAX_OPTIONS: usize = 32;

/// One filter of a chain: its name and its options in order; a `None` key is a positional (shorthand) value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilterText {
    /// The filter's name.
    pub name: String,
    /// The options: key (or `None` for a positional value) and the value with both escape levels removed.
    pub options: Vec<(Option<String>, String)>,
}

/// `av_get_token`: reads up to the first byte of `terms` that is not escaped or quoted, skipping leading white space;
/// `\x` is `x`, `'...'` is taken as it is, and trailing white space that is neither escaped nor quoted is dropped.
/// Returns the token and the rest (which starts at the terminating byte, if any).
fn get_token<'a>(text: &'a [u8], terms: &[u8]) -> (Vec<u8>, &'a [u8]) {
    let mut p = 0;
    while text.get(p).is_some_and(|c| WHITESPACES.contains(c)) {
        p += 1;
    }
    let mut out = Vec::with_capacity(text.len());
    let mut end = 0;
    while let Some(&c) = text.get(p) {
        if terms.contains(&c) {
            break;
        }
        p += 1;
        if c == b'\\'
            && let Some(&next) = text.get(p)
        {
            out.push(next);
            p += 1;
            end = out.len();
        } else if c == b'\'' {
            while let Some(&q) = text.get(p) {
                if q == b'\'' {
                    break;
                }
                out.push(q);
                p += 1;
            }
            if text.get(p).is_some() {
                p += 1;
                end = out.len();
            }
        } else {
            out.push(c);
        }
    }
    while out.len() > end && out.last().is_some_and(|c| WHITESPACES.contains(c)) {
        out.pop();
    }
    (out, text.get(p..).unwrap_or_default())
}

/// `is_key_char` of `opt.c`.
fn is_key_char(c: u8) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'/' | b'.')
}

/// `get_key` with `=` as the separator: the key and the rest after the `=`, or `None` when the text does not start
/// with a key followed by `=` (a positional value).
fn get_key(text: &[u8]) -> Option<(Vec<u8>, &[u8])> {
    let mut p = 0;
    while text.get(p).is_some_and(|c| WHITESPACES.contains(c)) {
        p += 1;
    }
    let start = p;
    while text.get(p).is_some_and(|&c| is_key_char(c)) {
        p += 1;
    }
    let key = text.get(start..p)?.to_vec();
    while text.get(p).is_some_and(|c| WHITESPACES.contains(c)) {
        p += 1;
    }
    if text.get(p) != Some(&b'=') {
        return None;
    }
    Some((key, text.get(p + 1..).unwrap_or_default()))
}

fn utf8(bytes: Vec<u8>) -> Result<String, Refused> {
    String::from_utf8(bytes).map_err(|_| Refused("a filter description that is not UTF-8"))
}

/// `ff_filter_opt_parse` without the filter's option table: the options of one filter, keyed or positional. A
/// positional value after a keyed one is refused (FFmpeg then rejects it as an unknown shorthand).
///
/// # Errors
///
/// [`Refused`] for a positional value after a keyed one, too many options, or text that is not UTF-8.
pub fn parse_options(args: &str) -> Result<Vec<(Option<String>, String)>, Refused> {
    let mut rest = args.as_bytes();
    let mut options = Vec::new();
    let mut keyed = false;
    while !rest.is_empty() {
        if options.len() >= MAX_OPTIONS {
            return Err(Refused("a filter with too many options"));
        }
        let (key, after_key) = match get_key(rest) {
            Some((key, after)) => (Some(utf8(key)?), after),
            None => (None, rest),
        };
        if key.is_none() && keyed {
            return Err(Refused("a positional filter option after a named one"));
        }
        keyed |= key.is_some();
        let (value, after) = get_token(after_key, b":");
        options.push((key, utf8(value)?));
        // The loop always advances: past the `:` or to the end.
        rest = after.get(1..).unwrap_or_default();
    }
    Ok(options)
}

/// The filters of a one-chain description (`-vf`), as the graph parser reads them.
///
/// # Errors
///
/// [`Refused`] for link labels, several chains, instance names, empty filters, or a description that is too long.
pub fn parse_chain(chain: &str) -> Result<Vec<FilterText>, Refused> {
    if chain.len() > MAX_CHAIN_LEN {
        return Err(Refused("a filter description that is too long"));
    }
    let mut rest = chain.as_bytes();
    let mut filters = Vec::new();
    loop {
        if filters.len() >= MAX_FILTERS {
            return Err(Refused("a filter chain with too many filters"));
        }
        while rest.first().is_some_and(|c| WHITESPACES.contains(c)) {
            rest = rest.get(1..).unwrap_or_default();
        }
        if rest.first() == Some(&b'[') {
            return Err(Refused("a filter description with link labels"));
        }
        let (name, after) = get_token(rest, b"=,;[");
        let name = utf8(name)?;
        if name.is_empty() || name.contains('@') {
            return Err(Refused("an empty or named filter"));
        }
        rest = after;
        let options = if rest.first() == Some(&b'=') {
            let (opts, after) = get_token(rest.get(1..).unwrap_or_default(), b"[],;");
            rest = after;
            parse_options(&utf8(opts)?)?
        } else {
            Vec::new()
        };
        while rest.first().is_some_and(|c| WHITESPACES.contains(c)) {
            rest = rest.get(1..).unwrap_or_default();
        }
        filters.push(FilterText { name, options });
        match rest.first() {
            None => return Ok(filters),
            Some(b',') => rest = rest.get(1..).unwrap_or_default(),
            Some(_) => return Err(Refused("a filter description with labels or several chains")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opt(key: Option<&str>, value: &str) -> (Option<String>, String) {
        (key.map(str::to_owned), value.to_owned())
    }

    #[test]
    fn get_token_removes_one_level_of_escapes_and_quotes() {
        assert_eq!(
            get_token(br"  a\,b'c,d'e  ,f", b","),
            (b"a,bc,de".to_vec(), b",f".as_slice())
        );
        assert_eq!(get_token(br"'x '  ", b","), (b"x ".to_vec(), b"".as_slice()));
        assert_eq!(get_token(br"x\ ", b","), (b"x ".to_vec(), b"".as_slice()));
        assert_eq!(get_token(br"'open", b","), (b"open".to_vec(), b"".as_slice()));
        assert_eq!(get_token(b"end\\", b","), (b"end\\".to_vec(), b"".as_slice()));
    }

    #[test]
    fn parse_chain_reads_jellyfins_and_stratos_forms_alike() {
        let jellyfin = parse_chain(
            r"setparams=color_primaries=bt709,scale=trunc(min(max(iw\,ih*a)\,1280)/2)*2:trunc(ow/a/2)*2,format=yuv420p",
        )
        .expect("parses");
        assert_eq!(jellyfin.len(), 3);
        assert_eq!(jellyfin[0].options, vec![opt(Some("color_primaries"), "bt709")]);
        assert_eq!(
            jellyfin[1].options,
            vec![
                opt(None, "trunc(min(max(iw,ih*a),1280)/2)*2"),
                opt(None, "trunc(ow/a/2)*2")
            ]
        );
        assert_eq!(jellyfin[2].options, vec![opt(None, "yuv420p")]);
        let stratos = parse_chain(
            r"scale=w=\'min(iw\,1920)\':h=\'min(ih\,1080)\':force_original_aspect_ratio=\'decrease\':force_divisible_by=\'2\',format=pix_fmts=\'yuv420p\'",
        )
        .expect("parses");
        assert_eq!(
            stratos[0].options,
            vec![
                opt(Some("w"), "min(iw,1920)"),
                opt(Some("h"), "min(ih,1080)"),
                opt(Some("force_original_aspect_ratio"), "decrease"),
                opt(Some("force_divisible_by"), "2"),
            ]
        );
        assert_eq!(
            stratos[1],
            FilterText {
                name: "format".into(),
                options: vec![opt(Some("pix_fmts"), "yuv420p")]
            }
        );
    }

    #[test]
    fn parse_chain_refuses_labels_chains_and_names() {
        assert!(parse_chain("[in]scale=640:360").is_err());
        assert!(parse_chain("scale=640:360[out]").is_err());
        assert!(parse_chain("scale=640:360;format=yuv420p").is_err());
        assert!(parse_chain("scale@a=640:360").is_err());
        assert!(parse_chain("scale=640:360,").is_err());
        assert!(parse_chain(&"a,".repeat(20)).is_err());
        assert!(parse_options("w=1:2").is_err());
    }
}
