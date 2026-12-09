// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Byte-exact scalar TrueHD and MLP PCM comparisons.

use sme_audio::{md5, mlp::Decoder};
use sme_media::mlp_header;
use std::{fs, path::Path};

fn decode(mut data: &[u8], rate: u32, channels: u32) -> Vec<u8> {
    let mut decoder = Decoder::default();
    let mut pcm = Vec::new();
    let mut offset = 0;
    while !data.is_empty() {
        let length = usize::from(u16::from_be_bytes(data[..2].try_into().unwrap()) & 0x0fff) * 2;
        assert!(length >= 4, "invalid access unit at {offset}");
        let (unit, remaining) = data.split_at(length);
        if let Some(frame) = decoder
            .decode(unit, |bytes| mlp_header::parse(bytes).ok().map(Into::into))
            .unwrap_or_else(|error| panic!("byte {offset}: {error}"))
        {
            assert_eq!(frame.sample_rate, rate);
            assert_eq!(frame.layout.count_ones(), channels);
            pcm.extend(frame.samples.into_iter().flat_map(i32::to_le_bytes));
        }
        offset += length;
        data = remaining;
    }
    pcm
}

#[test]
fn committed_truehd_fixtures() {
    for (stream, channels, expected) in [
        (
            include_bytes!("fixtures/truehd/truehd_st_48k.thd").as_slice(),
            2,
            "7f67d95a379e78c0740f8c48dfb0fe29",
        ),
        (
            include_bytes!("fixtures/truehd/truehd_51_48k.thd").as_slice(),
            6,
            "ea6b2ed513d486a08fbc0afc776d936b",
        ),
    ] {
        assert_eq!(md5::hex(&decode(stream, 48000, channels)), expected);
    }
}

#[test]
fn scalar_reference_pcm() {
    let Some(directory) = std::env::var_os("SME_MLP_GOLDENS") else {
        return;
    };
    let directory = Path::new(&directory);
    let list = fs::read_to_string(directory.join("cases.tsv")).unwrap();
    let mut different = Vec::new();
    for line in list.lines() {
        let fields: Vec<_> = line.split('\t').collect();
        let [name, codec, rate, channels] = fields.as_slice() else {
            panic!("invalid matrix row: {line}");
        };
        let input = fs::read(directory.join(format!("{name}.{codec}"))).unwrap();
        let expected = fs::read(directory.join(format!("{name}.reference.s32"))).unwrap();
        let result = std::panic::catch_unwind(|| decode(&input, rate.parse().unwrap(), channels.parse().unwrap()));
        match result {
            Ok(actual) if actual == expected => println!("{name}: {} PCM bytes exact", actual.len()),
            Ok(actual) => {
                let first = actual.iter().zip(&expected).position(|(a, b)| a != b);
                eprintln!(
                    "{name}: first mismatch {first:?}, lengths {} and {}",
                    actual.len(),
                    expected.len()
                );
                different.push(*name);
            }
            Err(_) => different.push(*name),
        }
    }
    assert!(different.is_empty(), "different: {different:?}");
}
