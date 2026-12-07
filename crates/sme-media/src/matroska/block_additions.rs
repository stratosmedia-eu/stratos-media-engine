// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2003-2008 The FFmpeg Project
// Copyright (c) 2020 Vacing Fang <vacingfang@tencent.com>
// Copyright (c) 2021 quietvoid
// Copyright (c) 2003-2004 The FFmpeg project
// Copyright (c) Stratos Contributors. Modified: safe block-addition mapping parser, 2026-10-26.
// Derived from: ffmpeg/libavformat/matroskadec.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/matroska.h @ 1041abdc962f
// Derived from: ffmpeg/libavformat/dovi_isom.c @ 1041abdc962f

//! Matroska `BlockAdditionMapping` metadata and Dolby Vision configuration records.

use super::ebml::{self, ElementHeader};
use crate::dovi_config::{self, DoviConfig};
use crate::malformed::{Malformed, Result};
use crate::source::ByteSource;
use crate::tag_list::MAX_TAG_VALUE;

const TRACK_BLOCK_ADDITION_MAPPING: u32 = 0x41E4;
const BLOCK_ADD_ID_VALUE: u32 = 0x41F0;
const BLOCK_ADD_ID_NAME: u32 = 0x41A4;
const BLOCK_ADD_ID_TYPE: u32 = 0x41E7;
const BLOCK_ADD_ID_EXTRA_DATA: u32 = 0x41ED;
const TYPE_DEFAULT: u64 = 0;
const TYPE_OPAQUE: u64 = 1;
const TYPE_ITU_T_T35: u64 = 4;
const TYPE_DVCC: u64 = 0x6476_6343;
const TYPE_DVVC: u64 = 0x6476_7643;

/// Maximum number of block-addition mappings accepted in one Matroska parent.
pub const MAX_BLOCK_ADDITION_MAPPINGS: usize = 128;
const MAX_DOVI_CONFIG_BYTES: u64 = 1_048_576;

/// One supported Matroska `BlockAdditionMapping`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockAdditionMapping {
    /// `BlockAddIDValue` matched against packet block-addition IDs.
    pub value: u64,
    /// Optional UTF-8 `BlockAddIDName`.
    pub name: Option<String>,
    /// `BlockAddIDType`; zero is the Matroska default type.
    pub type_id: u64,
    /// Dolby Vision record parsed from `BlockAddIDExtraData` for `dvcC` or `dvvC` types.
    pub dovi_config: Option<DoviConfig>,
}

/// Reads a parent's mappings in file order; unsupported type values are ignored as FFmpeg does.
pub fn read_mappings(source: &mut dyn ByteSource, parent: &ElementHeader) -> Result<Vec<BlockAdditionMapping>> {
    let mut mappings = Vec::new();
    for child in ebml::children(source, parent)? {
        if child.id != TRACK_BLOCK_ADDITION_MAPPING {
            continue;
        }
        if mappings.len() >= MAX_BLOCK_ADDITION_MAPPINGS {
            return Err(Malformed::new(child.offset, "too many block-addition mappings").into());
        }
        if let Some(mapping) = parse_mapping(source, &child)? {
            mappings.push(mapping);
        }
    }
    Ok(mappings)
}

/// Parses one `BlockAdditionMapping`; returns `None` for an unsupported `BlockAddIDType`.
pub fn parse_mapping(source: &mut dyn ByteSource, header: &ElementHeader) -> Result<Option<BlockAdditionMapping>> {
    if header.id != TRACK_BLOCK_ADDITION_MAPPING {
        return Err(Malformed::new(header.offset, "not a BlockAdditionMapping element").into());
    }
    let mut value = 0_u64;
    let mut name = None;
    let mut type_id = TYPE_DEFAULT;
    let mut extra_data = None;
    for child in ebml::children(source, header)? {
        match child.id {
            BLOCK_ADD_ID_VALUE => value = read_uint(source, &child)?,
            BLOCK_ADD_ID_NAME => {
                if child.data_size > MAX_TAG_VALUE as u64 {
                    return Err(Malformed::new(child.offset, "block-addition name exceeds limit").into());
                }
                let bytes = ebml::read_payload(source, &child)?;
                name = Some(ebml::parse_string(&bytes, child.data_offset())?.to_owned());
            }
            BLOCK_ADD_ID_TYPE => type_id = read_uint(source, &child)?,
            BLOCK_ADD_ID_EXTRA_DATA => extra_data = Some(child),
            _ => {}
        }
    }

    if !matches!(
        type_id,
        TYPE_DEFAULT | TYPE_OPAQUE | TYPE_ITU_T_T35 | TYPE_DVCC | TYPE_DVVC
    ) {
        return Ok(None);
    }
    let dovi_config = if matches!(type_id, TYPE_DVCC | TYPE_DVVC) {
        let extra = extra_data.ok_or(Malformed::new(header.offset, "Dolby Vision mapping has no extra data"))?;
        if extra.data_size > MAX_DOVI_CONFIG_BYTES {
            return Err(Malformed::new(extra.offset, "Dolby Vision config exceeds limit").into());
        }
        let bytes = ebml::read_payload(source, &extra)?;
        Some(dovi_config::parse_dovi_config(&bytes)?)
    } else {
        None
    };

    Ok(Some(BlockAdditionMapping {
        value,
        name,
        type_id,
        dovi_config,
    }))
}

fn read_uint(source: &mut dyn ByteSource, header: &ElementHeader) -> Result<u64> {
    let bytes = ebml::read_payload(source, header)?;
    ebml::parse_uint(&bytes, header.data_offset()).map_err(Into::into)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::SliceSource;

    #[test]
    fn parses_named_dvcc_and_dvvc_mappings() {
        let dvc_mapping = mapping(&[
            (&[0x41, 0xf0], &[3]),
            (&[0x41, 0xa4], b"Dolby Vision configuration"),
            (&[0x41, 0xe7], &TYPE_DVCC.to_be_bytes()),
            (&[0x41, 0xed], &[1, 2, 0x0a, 0x4d, 0x38]),
        ]);
        let parsed = parse_one(&dvc_mapping).expect("mapping").expect("supported mapping");
        assert_eq!(parsed.value, 3);
        assert_eq!(parsed.name.as_deref(), Some("Dolby Vision configuration"));
        assert_eq!(parsed.type_id, TYPE_DVCC);
        let config = parsed.dovi_config.expect("parsed dvcC");
        assert_eq!((config.profile, config.level), (5, 9));
        assert!(config.rpu_present && config.base_layer_present);

        let dvvc_type = TYPE_DVVC.to_be_bytes();
        let mapping = mapping(&[
            (&[0x41, 0xf0][..], &[4][..]),
            (&[0x41, 0xe7][..], dvvc_type.as_slice()),
            (&[0x41, 0xed][..], &[1, 0, 0x02, 0x09][..]),
        ]);
        let parsed = parse_one(&mapping).expect("mapping").expect("supported mapping");
        assert_eq!(parsed.type_id, TYPE_DVVC);
        assert_eq!(parsed.dovi_config.expect("parsed dvvC").profile, 1);
    }

    #[test]
    fn skips_unknown_types_and_retains_known_non_dovi_types() {
        let unknown = mapping(&[(&[0x41, 0xe7], &[0x99]), (&[0x41, 0xf0], &[7])]);
        assert!(parse_one(&unknown).expect("unknown mapping").is_none());

        let known = mapping(&[(&[0x41, 0xf0], &[1]), (&[0x41, 0xa4], b"opaque"), (&[0x41, 0xe7], &[1])]);
        let parsed = parse_one(&known).expect("opaque mapping").expect("known mapping");
        assert_eq!((parsed.value, parsed.type_id), (1, TYPE_OPAQUE));
        assert_eq!(parsed.name.as_deref(), Some("opaque"));
        assert_eq!(parsed.dovi_config, None);
    }

    #[test]
    fn rejects_malformed_mapping_and_dovi_payloads() {
        let no_config = mapping(&[(&[0x41, 0xe7], &TYPE_DVCC.to_be_bytes())]);
        assert!(parse_one(&no_config).is_err());
        let short_config = mapping(&[(&[0x41, 0xe7], &TYPE_DVCC.to_be_bytes()), (&[0x41, 0xed], &[1, 2, 3])]);
        assert!(parse_one(&short_config).is_err());
        assert!(parse_one(&[0x41, 0xe4, 0x82, 0x41]).is_err());
    }

    #[test]
    fn reads_multiple_mappings_and_skips_unrelated_children() {
        let known = mapping(&[(&[0x41, 0xf0], &[1]), (&[0x41, 0xe7], &[TYPE_OPAQUE as u8])]);
        let unknown = mapping(&[(&[0x41, 0xf0], &[9]), (&[0x41, 0xe7], &[0x99])]);
        let parent_data = [known, unknown, element(&[0x55, 0x55], &[])].concat();
        let parent = element(&[0x16, 0x54, 0xae, 0x6b], &parent_data);
        let mut source = SliceSource::new(&parent);
        let parent_header = ebml::read_header(&mut source, 0, parent.len() as u64).expect("parent");
        let mappings = read_mappings(&mut source, &parent_header).expect("mappings");
        assert_eq!(mappings.len(), 1);
        assert_eq!(mappings[0].value, 1);
    }

    proptest::proptest! {
        #[test]
        fn random_mapping_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..1024)) {
            let mut source = SliceSource::new(&bytes);
            let parent = header(TRACK_BLOCK_ADDITION_MAPPING, bytes.len() as u64);
            let _ = parse_mapping(&mut source, &parent);
        }
    }

    fn parse_one(bytes: &[u8]) -> Result<Option<BlockAdditionMapping>> {
        let mut source = SliceSource::new(bytes);
        let total = source.len();
        let header = ebml::read_header(&mut source, 0, total)?;
        parse_mapping(&mut source, &header)
    }

    fn header(id: u32, size: u64) -> ElementHeader {
        ElementHeader {
            offset: 0,
            id,
            header_size: 0,
            data_size: size,
            unknown_size: false,
        }
    }

    fn mapping(fields: &[(&[u8], &[u8])]) -> Vec<u8> {
        let payload = fields
            .iter()
            .map(|(id, data)| element(id, data))
            .collect::<Vec<_>>()
            .concat();
        element(&[0x41, 0xe4], &payload)
    }

    fn element(id: &[u8], payload: &[u8]) -> Vec<u8> {
        let mut out = id.to_vec();
        let size = payload.len();
        if size < 126 {
            out.push(0x80 | size as u8);
        } else {
            out.extend_from_slice(&[0x40 | ((size >> 8) as u8), size as u8]);
        }
        out.extend_from_slice(payload);
        out
    }
}
