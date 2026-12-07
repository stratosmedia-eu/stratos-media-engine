// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The RSO header against the pinned reference ffprobe 8.1.3-1 (H262). The goldens are read with `-f rso`; the first
//! packet's `pos` is the offset after the 8-byte header. The muxed files are made with `ffmpeg -f rso` (pcm_u8, mono);
//! the three edge cases are hand-built around the same header.

use sme_media::malformed::Error;
use sme_media::rso_header::{HEADER_SIZE, parse};

macro_rules! check {
    ($name:literal, $rate:expr, $size:expr) => {{
        let bytes = include_bytes!(concat!("fixtures/rso/", $name, ".rso"));
        let golden = include_str!(concat!("fixtures/rso/", $name, ".ffprobe.jsonc"));
        let header = parse(bytes).unwrap();
        assert_eq!(header.codec_name, "pcm_u8", "{}", $name);
        assert_eq!(header.sample_rate, $rate, "{}", $name);
        assert_eq!(header.data_size, $size, "{}", $name);
        assert_eq!(header.duration_samples, u64::from(header.data_size), "{}", $name);
        assert_eq!(header.data_offset, HEADER_SIZE as u64, "{}", $name);
        assert!(golden.contains("\"codec_name\": \"pcm_u8\""), "{}", $name);
        assert!(golden.contains("\"codec_tag\": \"0x0100\""), "{}", $name);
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
        assert!(
            golden.contains(&format!("\"duration_ts\": {}", header.duration_samples)),
            "{}",
            $name
        );
        // A file with no data has no packet, so the golden has no `pos`.
        if header.data_size > 0 {
            assert!(
                golden.contains(&format!("\"pos\": \"{}\"", header.data_offset)),
                "{}",
                $name
            );
        }
    }};
}

#[test]
fn headers_match_reference_ffprobe() {
    check!("rso_u8_mono_8000", 8000, 4000);
    check!("rso_u8_mono_11025", 11025, 3308);
    check!("rso_u8_mono_22050", 22050, 4410);
    check!("rso_u8_mono_65535", 65535, 6554);
    check!("rso_size_past_end", 8000, 4096);
    check!("rso_size_zero", 8000, 0);
    check!("rso_data_shorter_than_size", 8000, 4);
}

#[test]
fn adpcm_file_is_refused_like_the_reference() {
    // The reference fails with "Not yet implemented in FFmpeg, patches welcome" on the same bytes.
    let bytes = [0x01, 0x01, 0x00, 0x10, 0x1f, 0x40, 0x00, 0x00];
    assert!(matches!(parse(&bytes), Err(Error::Unsupported(_))));
}
