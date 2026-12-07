// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2020 Vacing Fang <vacingfang@tencent.com>
// Copyright (c) 2021 quietvoid
// Copyright (c) Stratos Contributors. Modified: Dolby Vision config parser, 2026-10-25.
// Derived from: ffmpeg/libavformat/dovi_isom.c @ 1041abdc962f

//! Parses Dolby Vision configuration records from `dvcC`, `dvvC` or `dvwC` boxes.

use crate::malformed::{Error, Malformed, Result};

/// Maximum Dolby Vision record size accepted (1 MiB).
const MAX_DOVI_CONFIG_BYTES: usize = 1_048_576;

/// Dolby Vision fields parsed from an ISO BMFF configuration record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DoviConfig {
    /// Dolby Vision configuration major version.
    pub version_major: u8,
    /// Dolby Vision configuration minor version.
    pub version_minor: u8,
    /// Dolby Vision profile (7 bits).
    pub profile: u8,
    /// Dolby Vision level (6 bits).
    pub level: u8,
    /// Whether an RPU is present.
    pub rpu_present: bool,
    /// Whether an enhancement layer is present.
    pub enhancement_layer_present: bool,
    /// Whether a base layer is present.
    pub base_layer_present: bool,
    /// Base-layer signal compatibility identifier (0 when omitted).
    pub compatibility_id: u8,
    /// Dolby Vision metadata compression code (0 when omitted).
    pub metadata_compression: u8,
}

/// Parses the payload of a `dvcC`, `dvvC` or `dvwC` box.
pub fn parse_dovi_config(bytes: &[u8]) -> Result<DoviConfig> {
    if bytes.len() > MAX_DOVI_CONFIG_BYTES {
        return Err(malformed(MAX_DOVI_CONFIG_BYTES, "Dolby Vision config exceeds limit"));
    }
    let core = bytes
        .get(..4)
        .ok_or_else(|| malformed(bytes.len(), "truncated Dolby Vision config"))?;
    let packed = u16::from_be_bytes(
        core.get(2..4)
            .and_then(|part| <[u8; 2]>::try_from(part).ok())
            .ok_or_else(|| malformed(2, "truncated Dolby Vision flags"))?,
    );
    let optional = bytes.get(4).copied().unwrap_or(0);
    Ok(DoviConfig {
        version_major: *core.first().ok_or_else(|| malformed(0, "missing major version"))?,
        version_minor: *core.get(1).ok_or_else(|| malformed(1, "missing minor version"))?,
        profile: ((packed >> 9) & 0x7f) as u8,
        level: ((packed >> 3) & 0x3f) as u8,
        rpu_present: packed & 4 != 0,
        enhancement_layer_present: packed & 2 != 0,
        base_layer_present: packed & 1 != 0,
        compatibility_id: optional >> 4,
        metadata_compression: (optional >> 2) & 3,
    })
}

fn malformed(offset: usize, reason: &'static str) -> Error {
    Error::Malformed(Malformed::new(u64::try_from(offset).unwrap_or(u64::MAX), reason))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hand_built_record_matches_ffmpeg_bit_layout() {
        let config = parse_dovi_config(&[1, 2, 0x0a, 0x4d, 0x38]).expect("valid dvcC should parse");
        assert_eq!((config.version_major, config.version_minor), (1, 2));
        assert_eq!((config.profile, config.level), (5, 9));
        assert!(config.rpu_present && config.base_layer_present);
        assert!(!config.enhancement_layer_present);
        assert_eq!((config.compatibility_id, config.metadata_compression), (3, 2));
    }

    #[test]
    fn optional_fields_default_and_short_inputs_fail() {
        let config = parse_dovi_config(&[1, 0, 0, 0]).expect("four-byte dvcC is supported");
        assert_eq!((config.compatibility_id, config.metadata_compression), (0, 0));
        assert!(parse_dovi_config(&[1, 0, 0]).is_err());
        assert!(parse_dovi_config(&[1, 0, 0, 0, 0x80]).is_ok());
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_records_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = parse_dovi_config(&bytes);
        }
    }
}
