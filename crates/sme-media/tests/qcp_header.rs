// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The QCP header against the pinned reference ffprobe 8.1.3-1 on hand-built headers (the reference has no QCP muxer).
//! The goldens hold the streams and the format: the codec from each GUID, the rate, the bit rate and the format name.

use sme_media::malformed::Error;
use sme_media::qcp_header::{PROBE_MAX, parse, probe_score};

macro_rules! check {
    ($name:literal, $codec:literal) => {{
        let bytes = include_bytes!(concat!("fixtures/qcp/", $name, ".qcp"));
        let golden = include_str!(concat!("fixtures/qcp/", $name, ".ffprobe.jsonc"));
        let header = parse(bytes).unwrap();
        assert_eq!(header.codec_name, $codec, "{}", $name);
        assert_eq!(header.sample_rate, 8000, "{}", $name);
        assert_eq!(header.bit_rate, 8800, "{}", $name);
        assert_eq!(header.rate_map, [None, Some(1), Some(2), None, Some(17)], "{}", $name);
        assert_eq!(probe_score(bytes), PROBE_MAX, "{}", $name);
        assert!(golden.contains(&format!("\"codec_name\": \"{}\"", header.codec_name)));
        assert!(golden.contains("\"sample_rate\": \"8000\""));
        assert!(golden.contains("\"channels\": 1"));
        assert!(golden.contains("\"format_name\": \"qcp\""));
        // Every prefix shorter than the 170-byte header is an error, never a panic.
        for len in 0..170 {
            assert!(parse(&bytes[..len]).is_err(), "prefix {len} of {}", $name);
        }
    }};
}

#[test]
fn headers_match_reference_ffprobe() {
    check!("qcp_qcelp_8000", "qcelp");
    check!("qcp_evrc_8000", "evrc");
    check!("qcp_smv_8000", "smv");
    check!("qcp_4gv_8000", "4gv");
}

#[test]
fn a_file_without_qlcm_is_malformed() {
    assert!(matches!(parse(b"RIFF\0\0\0\0WAVEfmt "), Err(Error::Malformed(_))));
}
