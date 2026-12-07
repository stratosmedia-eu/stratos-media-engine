// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Shared types of the Stratos Media Engine (SME).
//!
//! No engine code yet: the first research card decides the first slice.

/// The engine's version, taken from the workspace `Cargo.toml`.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The product name used in user-facing output. Never "ffmpeg" (E-03).
pub const PRODUCT_NAME: &str = "Stratos Media Engine";

/// Returns the greeting that proves the chain C# → C ABI → Rust works.
///
/// An empty `name` greets "world".
#[must_use]
pub fn hello(name: &str) -> String {
    let who = if name.is_empty() { "world" } else { name };
    format!("Hello, {who}, from {PRODUCT_NAME} {VERSION}")
}

/// True for `scheme:rest` (`concat:`, `rtsp://`, `file:`, `pipe:`): FFmpeg protocols. A single letter before the colon
/// is a Windows drive.
#[must_use]
pub fn has_protocol(url: &str) -> bool {
    let Some((scheme, _)) = url.split_once(':') else {
        return false;
    };
    scheme.len() > 1
        && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
}

/// Formats a URL for output (`stderr`, logs, `SME_REPORT`) with only its scheme, host, port and path (E-26,
/// LIVE-06): user information (`user:password@`) and query/fragment (`?…`, `#…`) are omitted so credentials and tokens
/// never leave the engine in messages. Plain local paths without a scheme are returned unchanged.
#[must_use]
pub fn format_url_for_output(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once(':') else {
        return url.to_owned();
    };
    if has_protocol(url) && scheme.eq_ignore_ascii_case("concat") && rest.contains('|') {
        let mut out = String::with_capacity(url.len());
        out.push_str(scheme);
        out.push(':');
        for (i, part) in rest.split('|').enumerate() {
            if i > 0 {
                out.push('|');
            }
            out.push_str(&format_single_url(part));
        }
        return out;
    }
    format_single_url(url)
}

fn format_single_url(url: &str) -> String {
    let mut out = String::new();
    let mut current = url;
    while has_protocol(current) {
        let Some((scheme, rest)) = current.split_once(':') else {
            break;
        };
        if let Some(after_slashes) = rest.strip_prefix("//") {
            let end = after_slashes.find(['/', '?', '#']).unwrap_or(after_slashes.len());
            let (authority, tail) = after_slashes.split_at(end);
            let host_port = authority.rsplit_once('@').map_or(authority, |(_, hp)| hp);
            let path = tail.split(['?', '#']).next().unwrap_or("");
            out.push_str(scheme);
            out.push_str("://");
            out.push_str(host_port);
            out.push_str(path);
            return out;
        }
        if has_protocol(rest) {
            out.push_str(scheme);
            out.push(':');
            current = rest;
            continue;
        }
        let path = rest.split(['?', '#']).next().unwrap_or("");
        out.push_str(scheme);
        out.push(':');
        out.push_str(path);
        return out;
    }
    out.push_str(current);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hello_with_name_greets_name() {
        assert_eq!(
            hello("Stratos"),
            format!("Hello, Stratos, from Stratos Media Engine {VERSION}")
        );
    }

    #[test]
    fn hello_empty_name_greets_world() {
        assert!(hello("").starts_with("Hello, world, from "));
    }

    #[test]
    fn product_name_never_says_ffmpeg() {
        assert!(!PRODUCT_NAME.to_lowercase().contains("ffmpeg"));
    }

    #[test]
    fn format_url_strips_userinfo_and_query_preserving_scheme_host_port_path() {
        for (raw, expected) in [
            ("http://user:pw123@127.0.0.1:9/x?token=pw123", "http://127.0.0.1:9/x"),
            (
                "http://user:pw123@127.0.0.1:8096/media/lease?token=pw123#frag",
                "http://127.0.0.1:8096/media/lease",
            ),
            ("http://user:pw123@127.0.0.1/x?a=1&b=2", "http://127.0.0.1/x"),
            ("http://user@127.0.0.1:9/x", "http://127.0.0.1:9/x"),
            ("http://user:p@ss:pw123@127.0.0.1:9/x?k=v", "http://127.0.0.1:9/x"),
            ("http://user:pw123@[::1]:8096/x?token=pw123", "http://[::1]:8096/x"),
            ("http://[::1]/x?token=pw123", "http://[::1]/x"),
            ("http://user:pw123@127.0.0.1:9?token=pw123", "http://127.0.0.1:9"),
            (
                "https://user:pw123@media.local:8443/live/stream.m3u8?key=pw123",
                "https://media.local:8443/live/stream.m3u8",
            ),
            (
                "rtsp://user:pw123@10.0.0.5:554/stream?token=pw123",
                "rtsp://10.0.0.5:554/stream",
            ),
            ("file:///tmp/out.srt?token=pw123", "file:///tmp/out.srt"),
            (
                "file://user:pw123@127.0.0.1/tmp/out.srt?token=pw123",
                "file://127.0.0.1/tmp/out.srt",
            ),
            ("file:/tmp/out.srt?token=pw123", "file:/tmp/out.srt"),
            ("pipe:1?secret=pw123", "pipe:1"),
            (
                "concat:http://user:pw123@127.0.0.1:9/a?token=pw123|http://user:pw123@127.0.0.1:9/b?token=pw123",
                "concat:http://127.0.0.1:9/a|http://127.0.0.1:9/b",
            ),
            (
                "cache:http://user:pw123@127.0.0.1:9/x?token=pw123",
                "cache:http://127.0.0.1:9/x",
            ),
            ("/media/movies/Who?.mkv", "/media/movies/Who?.mkv"),
            ("user@host/out.mp4", "user@host/out.mp4"),
            (r"C:\media\file.mkv", r"C:\media\file.mkv"),
            ("-", "-"),
            ("", ""),
        ] {
            let formatted = format_url_for_output(raw);
            assert_eq!(formatted, expected, "{raw}");
            assert!(!formatted.contains("pw123"), "{raw}: {formatted}");
        }
    }
}
