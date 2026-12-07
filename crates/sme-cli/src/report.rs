// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! `SME_REPORT` (E-26, LIVE-06): the served-or-fallback record. When the variable names a file, every `sme`
//! run appends one JSON line saying whether `sme` served the command itself or handed it to FFmpeg, so an operator can
//! see how much of their traffic the engine takes (Stratos reads it for its coverage view). Nothing is sent anywhere
//! (Stratos D-25), and the line holds no path, argument, URL user information or URL query in clear text: the arguments
//! appear only as a SHA-256 of the argument list, and the reason is a short code or a message whose URL details go
//! through [`crate::input::format_url_for_output`].
//!
//! A report that cannot be written never changes what `sme` does: every error is ignored without a message, so FFmpeg's
//! stderr stays what it was. Unset or empty means nothing is written.

use std::ffi::{OsStr, OsString};
use std::fmt::Write as _;
use std::io::Write as _;
use std::time::{SystemTime, UNIX_EPOCH};

/// The environment variable that names the report file.
pub const ENV_REPORT: &str = "SME_REPORT";

/// Whether `sme` served the command, handed it to FFmpeg, or started serving it and failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// `sme` answered the command with its own code.
    Served,
    /// The command went to the configured FFmpeg or ffprobe (or failed closed because there was none).
    Fallback,
    /// `sme` started serving the command and ended with an error.
    Failed,
}

/// What one run did.
#[derive(Debug, Clone, Copy)]
pub struct Record<'a> {
    /// Served, fallback, or failed.
    pub mode: Mode,
    /// The family (`probe`, `hls-direct`) when the command is in one, otherwise `None` (`-version`).
    pub family: Option<&'static str>,
    /// Why the command was handed over or failed; `None` when served. Without paths, values, URL userinfo or queries.
    pub reason: Option<&'a str>,
}

/// Appends the record to the file `SME_REPORT` names, if it is set. Errors are ignored.
pub fn report(record: Record<'_>, args: &[OsString]) {
    let Some(path) = std::env::var_os(ENV_REPORT).filter(|p| !p.is_empty()) else {
        return;
    };
    append(&path, &line(record, args, SystemTime::now()));
}

/// The JSON line (with its newline) for a record.
pub fn line(record: Record<'_>, args: &[OsString], now: SystemTime) -> String {
    let mut out = String::from("{\"time\":\"");
    out.push_str(&rfc3339(now));
    let _ = write!(
        out,
        "\",\"version\":\"{}\",\"mode\":\"{}\",\"family\":",
        sme_core::VERSION,
        match record.mode {
            Mode::Served => "served",
            Mode::Fallback => "fallback",
            Mode::Failed => "failed",
        }
    );
    match record.family {
        Some(family) => {
            let _ = write!(out, "\"{family}\"");
        }
        None => out.push_str("null"),
    }
    out.push_str(",\"reason\":");
    match record.reason {
        Some(reason) => escape_into(&mut out, reason),
        None => out.push_str("null"),
    }
    let _ = writeln!(out, ",\"args_hash\":\"{}\"}}", args_hash(args));
    out
}

/// Appends `line` with one `write`, so concurrent runs add whole lines (the file is opened for appending). Errors are
/// ignored.
fn append(path: &OsStr, line: &str) {
    let _ = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .and_then(|mut file| file.write_all(line.as_bytes()));
}

/// SHA-256 (hex) of the argument list: each argument's bytes followed by a NUL byte, so that `["a b"]` and `["a", "b"]`
/// differ.
pub fn args_hash(args: &[OsString]) -> String {
    let mut data = Vec::new();
    for arg in args {
        data.extend_from_slice(&bytes(arg));
        data.push(0);
    }
    sha256(&data).iter().fold(String::new(), |mut hex, byte| {
        let _ = write!(hex, "{byte:02x}");
        hex
    })
}

#[cfg(unix)]
fn bytes(arg: &OsStr) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    arg.as_bytes().to_vec()
}

#[cfg(not(unix))]
fn bytes(arg: &OsStr) -> Vec<u8> {
    arg.to_string_lossy().into_owned().into_bytes()
}

/// `YYYY-MM-DDTHH:MM:SSZ` (RFC 3339, UTC) of a time; the Unix epoch for a time before it.
fn rfc3339(time: SystemTime) -> String {
    let seconds = time.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let (days, rest) = (seconds / 86_400, seconds % 86_400);
    // Days to civil date (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    )
}

/// A JSON string: `\` `"` and control characters escaped.
fn escape_into(out: &mut String, value: &str) {
    out.push('"');
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if u32::from(c) < 32 => {
                let _ = write!(out, "\\u{:04x}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

const K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5, 0xd807aa98,
    0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786,
    0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8,
    0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13,
    0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819,
    0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a,
    0x5b9cca4f, 0x682e6ff3, 0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
    0xc67178f2,
];

/// SHA-256 (FIPS 180-4) of `data`: small and in-tree, so the crate takes no dependency for a hash of a few arguments.
pub fn sha256(data: &[u8]) -> [u8; 32] {
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    ];
    let mut message = data.to_vec();
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&(data.len() as u64 * 8).to_be_bytes());
    for block in message.chunks_exact(64) {
        let mut w = [0u32; 64];
        for (word, bytes) in w.iter_mut().zip(block.chunks_exact(4)) {
            *word = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let mut v = h;
        for i in 0..64 {
            let s1 = v[4].rotate_right(6) ^ v[4].rotate_right(11) ^ v[4].rotate_right(25);
            let ch = (v[4] & v[5]) ^ (!v[4] & v[6]);
            let t1 = v[7]
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = v[0].rotate_right(2) ^ v[0].rotate_right(13) ^ v[0].rotate_right(22);
            let maj = (v[0] & v[1]) ^ (v[0] & v[2]) ^ (v[1] & v[2]);
            let t2 = s0.wrapping_add(maj);
            v = [
                t1.wrapping_add(t2),
                v[0],
                v[1],
                v[2],
                v[3].wrapping_add(t1),
                v[4],
                v[5],
                v[6],
            ];
        }
        for (state, part) in h.iter_mut().zip(v) {
            *state = state.wrapping_add(part);
        }
    }
    let mut out = [0u8; 32];
    for (chunk, word) in out.chunks_exact_mut(4).zip(h) {
        chunk.copy_from_slice(&word.to_be_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn hex(data: &[u8]) -> String {
        sha256(data).iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn sha256_matches_the_fips_180_4_examples() {
        assert_eq!(
            hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
        // Two blocks of padding (the length lands in the second block).
        assert_eq!(
            hex(&[b'a'; 1_000]),
            "41edece42d63e8d9bf515a9ba6932e1c20cbc9f5a5d134645adb5db1b9737ea3"
        );
    }

    #[test]
    fn rfc3339_formats_the_epoch_a_leap_day_and_a_late_hour() {
        let at = |secs| rfc3339(UNIX_EPOCH + Duration::from_secs(secs));
        assert_eq!(at(0), "1970-01-01T00:00:00Z");
        assert_eq!(at(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(at(1_588_748_889), "2020-05-06T07:08:09Z");
        assert_eq!(at(1_767_225_599), "2025-12-31T23:59:59Z");
    }

    #[test]
    fn the_line_holds_the_fields_and_no_argument_text() {
        let args = [OsString::from("-i"), OsString::from("/secret/movie.mkv")];
        let text = line(
            Record {
                mode: Mode::Fallback,
                family: Some("probe"),
                reason: Some("not probed yet: streams.color_range"),
            },
            &args,
            UNIX_EPOCH + Duration::from_secs(1_588_748_889),
        );
        assert!(text.starts_with("{\"time\":\"2020-05-06T07:08:09Z\",\"version\":\""));
        assert!(
            text.contains(
                "\"mode\":\"fallback\",\"family\":\"probe\",\"reason\":\"not probed yet: streams.color_range\""
            )
        );
        assert!(text.ends_with("\"}\n"));
        assert!(!text.contains("secret") && !text.contains("movie"));
        assert_eq!(text.matches('\n').count(), 1);
    }

    #[test]
    fn served_lines_have_null_reason_and_family_without_a_family() {
        let text = line(
            Record {
                mode: Mode::Served,
                family: None,
                reason: None,
            },
            &[],
            UNIX_EPOCH,
        );
        assert!(text.contains("\"mode\":\"served\",\"family\":null,\"reason\":null"));
    }

    #[test]
    fn args_hash_separates_arguments_and_reasons_are_escaped() {
        let one = args_hash(&[OsString::from("a b")]);
        let two = args_hash(&[OsString::from("a"), OsString::from("b")]);
        assert_ne!(one, two);
        assert_eq!(one.len(), 64);
        let mut out = String::new();
        escape_into(&mut out, "a\"b\\c\n");
        assert_eq!(out, "\"a\\\"b\\\\c\\u000a\"");
    }

    #[test]
    fn append_to_an_unwritable_path_is_silent() {
        append(OsStr::new("/nonexistent-directory/report.jsonl"), "x\n");
    }

    #[test]
    fn failed_lines_carry_mode_failed_family_and_reason() {
        let text = line(
            Record {
                mode: Mode::Failed,
                family: Some("probe"),
                reason: Some("stdout_write"),
            },
            &[],
            UNIX_EPOCH,
        );
        assert!(text.contains("\"mode\":\"failed\",\"family\":\"probe\",\"reason\":\"stdout_write\""));
    }

    #[test]
    fn url_userinfo_and_query_do_not_appear_in_the_report_line() {
        let args = [
            OsString::from("-i"),
            OsString::from("http://user:pw123@127.0.0.1:9/x?token=pw123"),
        ];
        let text = line(
            Record {
                mode: Mode::Fallback,
                family: Some("hls-direct"),
                reason: Some("unsupported_input"),
            },
            &args,
            UNIX_EPOCH,
        );
        assert!(!text.contains("pw123"), "{text}");
        assert!(!text.contains("token="), "{text}");
        assert!(!text.contains("user:"), "{text}");
    }
}
