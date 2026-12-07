// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2003-2008 The FFmpeg Project
// Copyright (c) Stratos Contributors. Modified: bounded Matroska frame content-encoding selection, 2026-12-06.
// Derived from: jellyfin-ffmpeg/libavformat/matroskadec.c @ 7250de8375a4

//! Selects the frame-scope header-stripping case of FFmpeg's Matroska content decoding.

use super::ebml::{ElementHeader, children, parse_uint, read_payload};
use super::header_strip::HeaderStripTrack;
use crate::malformed::{Error, Malformed, Result};
use crate::source::ByteSource;

const CONTENT_ENCODING: u32 = 0x6240;
const CONTENT_ENCODING_ORDER: u32 = 0x5031;
const CONTENT_ENCODING_SCOPE: u32 = 0x5032;
const CONTENT_ENCODING_TYPE: u32 = 0x5033;
const CONTENT_COMPRESSION: u32 = 0x5034;
const CONTENT_ENCRYPTION: u32 = 0x5035;
const CONTENT_COMP_ALGO: u32 = 0x4254;
const CONTENT_COMP_SETTINGS: u32 = 0x4255;

/// Actual prefixes are codec headers, generally a few bytes. This caps retained data at 512 KiB across 128 tracks.
const MAX_PACKET_HEADER_PREFIX_BYTES: u64 = 4096;
/// Bounds the child walks as well as the payload of a single ContentEncodings element.
const MAX_ENCODING_BYTES: u64 = 2 * MAX_PACKET_HEADER_PREFIX_BYTES;

pub(crate) fn read_prefix(source: &mut dyn ByteSource, header: &ElementHeader) -> Result<HeaderStripTrack> {
    if header.data_size > MAX_ENCODING_BYTES {
        return Err(Error::Unsupported("Matroska ContentEncodings above the metadata limit"));
    }
    let entries = children(source, header)?;
    let encoding = single(&entries, CONTENT_ENCODING)?.ok_or(Error::Unsupported(
        "Matroska ContentEncodings without a ContentEncoding",
    ))?;
    let fields = children(source, encoding)?;

    // matroskadec.c:555-582 and 2048-2120; omitted type, scope and algorithm mean compression, frames and zlib.
    let kind = uint(source, &fields, CONTENT_ENCODING_TYPE, 0)?;
    if single(&fields, CONTENT_ENCRYPTION)?.is_some() || kind == 1 {
        return Err(Error::Unsupported("Matroska track encryption"));
    }
    if kind != 0 {
        return Err(Error::Unsupported("unknown Matroska content encoding type"));
    }

    let compression = single(&fields, CONTENT_COMPRESSION)?.ok_or(Error::Unsupported(
        "Matroska ContentEncoding without ContentCompression",
    ))?;
    let compression_fields = children(source, compression)?;
    match uint(source, &compression_fields, CONTENT_COMP_ALGO, 0)? {
        0 => return Err(Error::Unsupported("Matroska zlib content compression")),
        1 => return Err(Error::Unsupported("Matroska bzlib content compression")),
        2 => return Err(Error::Unsupported("Matroska LZO content compression")),
        3 => {}
        _ => return Err(Error::Unsupported("unknown Matroska content compression algorithm")),
    }

    if uint(source, &fields, CONTENT_ENCODING_ORDER, 0)? != 0 || uint(source, &fields, CONTENT_ENCODING_SCOPE, 1)? != 1
    {
        return Err(Error::Unsupported(
            "Matroska content encoding outside a single frame scope",
        ));
    }

    let Some(settings) = single(&compression_fields, CONTENT_COMP_SETTINGS)? else {
        return HeaderStripTrack::from_content_comp_settings(&[], compression.offset);
    };
    if settings.data_size > MAX_PACKET_HEADER_PREFIX_BYTES {
        return Err(Error::Unsupported("Matroska header stripping prefix above the limit"));
    }
    HeaderStripTrack::from_content_comp_settings(&read_payload(source, settings)?, settings.offset)
}

fn single(fields: &[ElementHeader], id: u32) -> Result<Option<&ElementHeader>> {
    let mut matches = fields.iter().filter(|field| field.id == id);
    let first = matches.next();
    if matches.next().is_some() {
        return Err(Error::Unsupported("repeated Matroska content encoding fields"));
    }
    Ok(first)
}

fn uint(source: &mut dyn ByteSource, fields: &[ElementHeader], id: u32, default: u64) -> Result<u64> {
    let Some(field) = single(fields, id)? else {
        return Ok(default);
    };
    let len =
        usize::try_from(field.data_size).map_err(|_| Malformed::new(field.offset, "integer longer than 8 bytes"))?;
    let mut bytes = [0; 8];
    let payload = bytes
        .get_mut(..len)
        .ok_or(Malformed::new(field.offset, "integer longer than 8 bytes"))?;
    source.read_exact_at(field.data_offset(), payload)?;
    Ok(parse_uint(payload, field.offset)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::SliceSource;

    proptest::proptest! {
        #[test]
        fn arbitrary_content_encoding_payload_is_bounded(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..1024)) {
            let header = ElementHeader {
                offset: 0,
                id: 0x6D80,
                header_size: 0,
                data_size: u64::try_from(bytes.len()).expect("small buffer"),
                unknown_size: false,
            };
            let _ = read_prefix(&mut SliceSource::new(&bytes), &header);
        }
    }
}
