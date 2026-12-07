// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2001 Fabrice Bellard
// Copyright (c) 2009 Baptiste Coudurier <baptiste dot coudurier at gmail dot com>
// Copyright (c) Stratos Contributors. Modified: ported FLAC dfLa box validation, 2026-10-26.
// Derived from: ffmpeg/libavformat/mov.c @ 1041abdc962f

//! Parses the FLAC-specific `dfLa` box and its first STREAMINFO metadata block.

use crate::flac_streaminfo::{FlacStreamInfo, parse as parse_streaminfo};
use crate::malformed::Malformed;

const DFLA_HEADER_BYTES: usize = 8;
const STREAMINFO_BLOCK_TYPE: u8 = 0;
const STREAMINFO_BYTES: usize = 34;
/// MOV rejects a FLAC-specific box larger than one GiB.
const MAX_DFLA_BYTES: usize = 1 << 30;
/// MOV requires version/flags, the first block header, and a 34-byte STREAMINFO.
const MIN_DFLA_BYTES: usize = DFLA_HEADER_BYTES + STREAMINFO_BYTES;

/// Parse a `dfLa` box payload and return its first FLAC STREAMINFO block.
pub fn parse(bytes: &[u8]) -> Result<FlacStreamInfo, Malformed> {
    if bytes.len() < MIN_DFLA_BYTES {
        return Err(Malformed::new(
            u64::try_from(bytes.len()).unwrap_or(u64::MAX),
            "truncated FLAC dfLa box",
        ));
    }
    if bytes.len() > MAX_DFLA_BYTES {
        return Err(Malformed::new(0, "FLAC dfLa box exceeds MOV limit"));
    }
    if bytes.first().copied() != Some(0) {
        return Err(Malformed::new(0, "unsupported FLAC dfLa version"));
    }
    let block_header = bytes
        .get(4..DFLA_HEADER_BYTES)
        .ok_or(Malformed::new(4, "truncated FLAC metadata block header"))?;
    let block_type = block_header
        .first()
        .copied()
        .ok_or(Malformed::new(4, "truncated FLAC metadata block header"))?
        & 0x7f;
    if block_type != STREAMINFO_BLOCK_TYPE {
        return Err(Malformed::new(4, "STREAMINFO must be first FLAC metadata block"));
    }
    let size_bytes = block_header
        .get(1..4)
        .ok_or(Malformed::new(5, "truncated FLAC metadata block size"))?;
    let size = size_bytes
        .iter()
        .try_fold(0_u32, |value, byte| {
            value
                .checked_mul(256)
                .and_then(|next| next.checked_add(u32::from(*byte)))
        })
        .ok_or(Malformed::new(5, "FLAC metadata block size overflow"))?;
    if size != u32::try_from(STREAMINFO_BYTES).unwrap_or(u32::MAX) {
        return Err(Malformed::new(5, "STREAMINFO block must be 34 bytes"));
    }
    let end = DFLA_HEADER_BYTES
        .checked_add(STREAMINFO_BYTES)
        .ok_or(Malformed::new(4, "FLAC STREAMINFO offset overflow"))?;
    let payload = bytes.get(DFLA_HEADER_BYTES..end).ok_or(Malformed::new(
        u64::try_from(bytes.len()).unwrap_or(u64::MAX),
        "truncated FLAC STREAMINFO",
    ))?;
    parse_streaminfo(payload)
}

#[cfg(test)]
mod tests {
    use super::{DFLA_HEADER_BYTES, STREAMINFO_BYTES, parse};
    use crate::flac_streaminfo::parse as parse_streaminfo;

    const GENERATED_FLAC: &[u8] = include_bytes!("../../tests/fixtures/audio_flac.flac");

    fn dfla_with_streaminfo() -> Vec<u8> {
        let marker = GENERATED_FLAC
            .windows(4)
            .position(|window| window == b"fLaC")
            .expect("FLAC marker");
        let start = marker.checked_add(8).expect("small fixture offset");
        let end = start.checked_add(STREAMINFO_BYTES).expect("small STREAMINFO size");
        let streaminfo = GENERATED_FLAC.get(start..end).expect("complete generated STREAMINFO");
        let mut bytes = vec![0, 0, 0, 0, 0x80, 0, 0, 34];
        bytes.extend_from_slice(streaminfo);
        bytes
    }

    #[test]
    fn dfla_streaminfo_matches_the_generated_flac_fields() {
        let streaminfo = dfla_with_streaminfo();
        let result = parse(&streaminfo).expect("valid dfLa");
        let payload = streaminfo
            .get(DFLA_HEADER_BYTES..)
            .expect("STREAMINFO follows block header");
        let direct = parse_streaminfo(payload).expect("generated STREAMINFO");
        assert_eq!(result, direct);
        assert_eq!(
            (result.sample_rate, result.channels, result.bits_per_sample),
            (8_000, 1, 16)
        );
    }

    #[test]
    fn malformed_dfla_version_block_type_and_size_are_rejected() {
        let valid = dfla_with_streaminfo();
        for (offset, value) in [(0, 1), (4, 1), (7, 33)] {
            let mut changed = valid.clone();
            if let Some(byte) = changed.get_mut(offset) {
                *byte = value;
            }
            assert!(parse(&changed).is_err());
        }
        for length in 0..DFLA_HEADER_BYTES + STREAMINFO_BYTES {
            assert!(parse(valid.get(..length).unwrap_or_default()).is_err());
        }
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_dfla_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..256)) {
            let _ = parse(&bytes);
        }
    }
}
