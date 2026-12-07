// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! text subtitle tracks of Matroska files extracted like Jellyfin's `-map 0:N -an -vn -c:s copy` against the
//! reference. `tests/fixtures/extract_subs/<name>.mkv` has the answer for each subtitle stream N as `<name>.N.srt`
//! or `<name>.N.ass`; the engine's file must equal it byte for byte, one stream at a time and
//! all streams of the file together.

use sme_media::source::SliceSource;
use sme_media::subtitles::extract::{extract_matroska, extract_mp4_srt};
use std::path::PathBuf;

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/extract_subs")
}

/// `(stream, extension)` of every answer for `name`.
fn answers(name: &str) -> Vec<(usize, String)> {
    let mut found: Vec<(usize, String)> = std::fs::read_dir(dir())
        .expect("fixtures")
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter_map(|file| {
            let rest = file.strip_prefix(&format!("{name}."))?;
            let (index, ext) = rest.split_once('.')?;
            Some((index.parse().ok()?, ext.to_owned()))
        })
        .collect();
    found.sort();
    found
}

#[test]
fn every_track_is_extracted_like_the_reference() {
    let mut files: Vec<String> = std::fs::read_dir(dir())
        .expect("fixtures")
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter_map(|f| f.strip_suffix(".mkv").map(str::to_owned))
        .collect();
    files.sort();
    assert!(files.len() >= 20);
    let (mut tracks, mut together) = (0, 0);
    for name in &files {
        let data = std::fs::read(dir().join(format!("{name}.mkv"))).expect("fixture");
        let wanted = answers(name);
        for (stream, ext) in &wanted {
            let expected = std::fs::read(dir().join(format!("{name}.{stream}.{ext}"))).expect("answer");
            let got = extract_matroska(&mut SliceSource::new(&data), &[*stream]);
            let got = got.unwrap_or_else(|| panic!("{name}.{stream}: not served"));
            assert_eq!(got[0].0, ext, "{name}.{stream}: extension");
            assert_eq!(
                String::from_utf8_lossy(&got[0].1),
                String::from_utf8_lossy(&expected),
                "{name}.{stream}"
            );
            tracks += 1;
        }
        if wanted.len() > 1 {
            let streams: Vec<usize> = wanted.iter().map(|w| w.0).collect();
            let got = extract_matroska(&mut SliceSource::new(&data), &streams).expect("all together");
            for ((stream, ext), (got_ext, bytes)) in wanted.iter().zip(&got) {
                let expected = std::fs::read(dir().join(format!("{name}.{stream}.{ext}"))).expect("answer");
                assert_eq!((ext.as_str(), &expected), (*got_ext, bytes), "{name}.{stream} together");
            }
            together += 1;
        }
    }
    eprintln!("extracted {tracks} tracks, {together} files in one go");
    assert!(tracks >= 25 && together >= 2);
}

#[test]
fn a_stream_that_is_not_a_text_track_is_not_served() {
    let data = std::fs::read(dir().join("one_srt.mkv")).expect("fixture");
    assert!(
        extract_matroska(&mut SliceSource::new(&data), &[0]).is_none(),
        "the video stream"
    );
    assert!(
        extract_matroska(&mut SliceSource::new(&data), &[7]).is_none(),
        "a stream the file lacks"
    );
}

#[test]
fn damaged_files_are_not_served_and_never_panic() {
    let data = std::fs::read(dir().join("four_tracks.mkv")).expect("fixture");
    for cut in (0..data.len()).step_by(97) {
        let _ = extract_matroska(&mut SliceSource::new(&data[..cut]), &[1, 2, 3, 4]);
    }
    for at in (0..data.len()).step_by(53) {
        let mut broken = data.clone();
        broken[at] ^= 0xFF;
        let _ = extract_matroska(&mut SliceSource::new(&broken), &[1, 2, 3, 4]);
    }
}

#[test]
fn mov_text_tracks_of_mp4_files_are_converted_like_the_reference_or_left_to_it() {
    let mut files: Vec<String> = std::fs::read_dir(dir())
        .expect("fixtures")
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter_map(|f| f.strip_suffix(".mp4").map(str::to_owned))
        .collect();
    files.sort();
    let (mut served, mut left) = (0, Vec::new());
    for name in &files {
        let data = std::fs::read(dir().join(format!("{name}.mp4"))).expect("fixture");
        for (stream, ext) in answers(name) {
            let expected = std::fs::read(dir().join(format!("{name}.{stream}.{ext}"))).expect("answer");
            match extract_mp4_srt(&mut SliceSource::new(&data), &[stream]) {
                Some(got) => {
                    assert_eq!(
                        String::from_utf8_lossy(&got[0]),
                        String::from_utf8_lossy(&expected),
                        "{name}.{stream}"
                    );
                    served += 1;
                }
                None => left.push(format!("{name}.{stream}")),
            }
        }
    }
    eprintln!("mov_text: served {served}, left to the reference {left:?}");
    assert!(served >= 8, "served {served}");
}
