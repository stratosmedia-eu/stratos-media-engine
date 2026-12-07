// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The DTS-HD header against the pinned reference ffprobe 8.1.3-1 on hand-built files (the reference has no `dtshd` muxer;
//! the DTS data in `STRMDATA` is its `dca` encoder's, S32). The goldens hold the stream, the `fileinfo` tag and the first
//! packet, whose `pos` is the start of the `STRMDATA` data.

use sme_media::dtshd_header::{PROBE_SCORE, parse, probe_score};
use sme_media::malformed::Error;

macro_rules! check {
    ($name:literal, $rate:expr, $channels:expr, $duration:expr, $padding:expr, $fileinfo:expr) => {{
        let bytes = include_bytes!(concat!("fixtures/dtshd/", $name, ".dtshd"));
        let golden = include_str!(concat!("fixtures/dtshd/", $name, ".ffprobe.jsonc"));
        let header = parse(bytes).unwrap();
        assert_eq!(probe_score(bytes), PROBE_SCORE, "{}", $name);
        assert_eq!(header.sample_rate, $rate, "{}", $name);
        assert_eq!(header.channels, $channels, "{}", $name);
        assert_eq!(header.duration, $duration, "{}", $name);
        assert_eq!(header.initial_padding, $padding, "{}", $name);
        assert_eq!(header.fileinfo.as_deref(), $fileinfo, "{}", $name);
        assert_eq!(header.data_end, bytes.len() as u64, "{}", $name);
        assert!(
            golden.contains(&format!("\"sample_rate\": \"{}\"", header.sample_rate)),
            "{}",
            $name
        );
        assert!(
            golden.contains(&format!("\"channels\": {}", header.channels)),
            "{}",
            $name
        );
        if let Some(duration) = header.duration {
            assert!(golden.contains(&format!("\"duration_ts\": {duration}")), "{}", $name);
            assert!(
                golden.contains(&format!("\"start_pts\": {}", header.initial_padding)),
                "{}",
                $name
            );
        }
        assert!(
            golden.contains(&format!("\"pos\": \"{}\"", header.data_offset)),
            "{}",
            $name
        );
        match header.fileinfo {
            Some(text) => assert!(golden.contains(&format!("\"fileinfo\": \"{}\"", String::from_utf8_lossy(&text)))),
            None => assert!(!golden.contains("\"fileinfo\""), "{}", $name),
        }
        // Every prefix is a result, never a panic.
        for len in (0..bytes.len().min(200)).chain([bytes.len() - 1]) {
            let _ = parse(&bytes[..len]);
        }
    }};
}

#[test]
fn headers_match_reference_ffprobe() {
    check!(
        "dtshd_stereo_48000",
        48000,
        2,
        Some(9728),
        0,
        Some(&b"made by hand"[..])
    );
    check!("dtshd_padded_nofileinfo", 48000, 2, Some(9728), 300, None);
    check!("dtshd_unknown_chunk_first", 48000, 2, Some(9728), 0, None);
}

#[test]
fn a_file_without_aupr_hdr_has_no_header_values() {
    let bytes = include_bytes!("fixtures/dtshd/dtshd_no_aupr.dtshd");
    let header = parse(bytes).unwrap();
    assert_eq!((header.sample_rate, header.channels, header.duration), (0, 0, None));
    let golden = include_str!("fixtures/dtshd/dtshd_no_aupr.ffprobe.jsonc");
    assert!(golden.contains(&format!("\"pos\": \"{}\"", header.data_offset)));
}

#[test]
fn a_truncated_chunk_header_before_the_data_is_malformed() {
    let bytes = include_bytes!("fixtures/dtshd/dtshd_stereo_48000.dtshd");
    // cut inside the AUPR-HDR chunk: no STRMDATA seen
    assert!(matches!(parse(&bytes[..60]), Err(Error::Malformed(_))));
    assert!(matches!(parse(b"RIFF\0\0\0\0WAVE"), Err(Error::Malformed(_))));
}
