// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.
//! VID-01: the yuv420p scaler against the reference's `-vf scale=W:H` output (corpus/golden/fixtures-video-scale),
//! byte for byte, and random sizes and bytes never panic.
use proptest::prelude::*;
use sme_media::video::scale::{ScaleError, Yuv420Scaler, yuv420_frame_len};
use sme_media::video::y4m::{FRAME_MARKER, parse_header};
use std::path::{Path, PathBuf};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../corpus/golden/fixtures-video-scale")
}

/// Scales a whole y4m file the way `sme` serves it.
fn scale_file(input: &[u8], w: u32, h: u32) -> Vec<u8> {
    let header = parse_header(input).expect("fixture header");
    let mut out = header
        .output_line(w, h, header.scaled_aspect(w, h).expect("aspect"))
        .into_bytes();
    let stride = header.frame_len + FRAME_MARKER.len();
    let frames = &input[header.header_len..];
    assert_eq!(frames.len() % stride, 0);
    let scaler = (w, h) != (header.width, header.height);
    let mut s = Yuv420Scaler::new(header.width, header.height, w, h).expect("scaler");
    let mut dst = vec![0; yuv420_frame_len(w, h).expect("size")];
    for frame in frames.chunks_exact(stride) {
        assert_eq!(&frame[..6], FRAME_MARKER);
        out.extend_from_slice(FRAME_MARKER);
        if scaler {
            s.scale(&frame[6..], &mut dst).expect("scale");
            out.extend_from_slice(&dst);
        } else {
            out.extend_from_slice(&frame[6..]);
        }
    }
    out
}

#[test]
fn scale_matches_the_reference_on_every_fixture() {
    let mut checked = 0;
    for entry in std::fs::read_dir(fixtures()).expect("fixtures dir") {
        let path = entry.expect("entry").path();
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_owned();
        let Some((input, size)) = name.strip_suffix(".y4m").and_then(|n| n.split_once(".to_")) else {
            continue;
        };
        let (w, h) = size.split_once('x').expect("WxH");
        let (w, h): (u32, u32) = (w.parse().expect("W"), h.parse().expect("H"));
        let source = std::fs::read(fixtures().join(format!("{input}.y4m"))).expect("input");
        let expected = std::fs::read(&path).expect("expected");
        assert!(
            scale_file(&source, w, h) == expected,
            "{name} differs from the reference"
        );
        checked += 1;
    }
    assert_eq!(checked, 14, "every fixture pair is checked");
}

#[test]
fn scale_refuses_ratios_the_reference_cascades() {
    assert_eq!(Yuv420Scaler::new(320, 240, 1, 1).err(), Some(ScaleError::Cascade));
    assert_eq!(Yuv420Scaler::new(16384, 16, 63, 16).err(), Some(ScaleError::Cascade));
}

#[test]
fn scale_refuses_sizes_out_of_range_and_wrong_buffers() {
    assert_eq!(Yuv420Scaler::new(0, 2, 2, 2).err(), Some(ScaleError::Dimension));
    assert_eq!(Yuv420Scaler::new(2, 2, 16385, 2).err(), Some(ScaleError::Dimension));
    let mut s = Yuv420Scaler::new(4, 4, 2, 2).expect("scaler");
    assert_eq!(s.scale(&[0; 23], &mut [0; 6]), Err(ScaleError::Buffer));
    assert_eq!(s.scale(&[0; 24], &mut [0; 7]), Err(ScaleError::Buffer));
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn scale_random_sizes_never_panic(sw in 1u32..80, sh in 1u32..80, dw in 1u32..80, dh in 1u32..80, seed: u8) {
        if let Ok(mut s) = Yuv420Scaler::new(sw, sh, dw, dh) {
            let src: Vec<u8> = (0..yuv420_frame_len(sw, sh).unwrap_or(0))
                .map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed))
                .collect();
            let mut dst = vec![0; yuv420_frame_len(dw, dh).unwrap_or(0)];
            prop_assert!(s.scale(&src, &mut dst).is_ok());
        }
    }

    #[test]
    fn parse_header_random_bytes_never_panic(data in proptest::collection::vec(any::<u8>(), 0..200)) {
        let _ = parse_header(&data);
        let mut text = b"YUV4MPEG2 ".to_vec();
        text.extend(data.iter().map(|b| b" WHFIACX0123456789:p420jpeg=\n"[usize::from(*b) % 29]));
        let _ = parse_header(&text);
    }
}
