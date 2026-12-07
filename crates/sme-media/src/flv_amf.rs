// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.
// Copyright (c) 2003 The FFmpeg Project
// Copyright (c) 2006 The FFmpeg Project
// Derived from: ffmpeg/libavformat/flvdec.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/flv.h @ 1041abdc962f
// Modified: bounded AMF0 metadata parsing with an explicit container stack.

//! Reads the AMF0 values used by FLV `onMetaData` script tags.

use crate::malformed::{Error, Malformed, Result};

/// Maximum bytes accepted from one FLV script tag.
pub const MAX_AMF_BYTES: usize = 1024 * 1024;
/// Maximum elements allowed in one AMF array or object.
pub const MAX_AMF_ITEMS: usize = 100_000;
/// Maximum explicit AMF container nesting depth.
pub const MAX_AMF_DEPTH: usize = 16;

/// Supported AMF0 values.
#[derive(Debug, Clone, PartialEq)]
pub enum AmfValue {
    /// IEEE-754 number.
    Number(f64),
    /// AMF boolean.
    Boolean(bool),
    /// UTF-8 string.
    String(String),
    /// Object or ECMA array keyed by property name.
    Object(Vec<(String, AmfValue)>),
    /// Strict array preserving element order.
    Array(Vec<AmfValue>),
    /// Null, undefined, or unsupported marker with no payload.
    Null,
}

impl AmfValue {
    /// Looks up one object property by its exact name.
    pub fn get(&self, key: &str) -> Option<&Self> {
        match self {
            Self::Object(fields) => fields.iter().find(|(name, _)| name == key).map(|(_, value)| value),
            _ => None,
        }
    }
}

#[derive(Clone, Copy)]
enum ContainerKind {
    Object,
    EcmaArray,
    Array(usize),
}

struct Frame {
    kind: ContainerKind,
    key: Option<String>,
    fields: Vec<(String, AmfValue)>,
    values: Vec<AmfValue>,
    items: usize,
}

impl Frame {
    fn new(kind: ContainerKind, key: Option<String>) -> Self {
        Self {
            kind,
            key,
            fields: Vec::new(),
            values: Vec::new(),
            items: 0,
        }
    }

    fn into_value(self) -> AmfValue {
        match self.kind {
            ContainerKind::Array(_) => AmfValue::Array(self.values),
            ContainerKind::Object | ContainerKind::EcmaArray => AmfValue::Object(self.fields),
        }
    }

    fn is_complete(&self) -> bool {
        matches!(self.kind, ContainerKind::Array(remaining) if remaining == 0)
    }
}

struct Reader<'a> {
    data: &'a [u8],
    position: usize,
}

impl Reader<'_> {
    fn take(&mut self, size: usize) -> Result<&[u8]> {
        let end = self
            .position
            .checked_add(size)
            .ok_or_else(|| self.error("AMF bounds overflow"))?;
        let bytes = self
            .data
            .get(self.position..end)
            .ok_or_else(|| self.error("truncated AMF value"))?;
        self.position = end;
        Ok(bytes)
    }

    fn u8(&mut self) -> Result<u8> {
        self.take(1)?
            .first()
            .copied()
            .ok_or_else(|| self.error("truncated AMF byte"))
    }

    fn u16(&mut self) -> Result<u16> {
        let bytes = self.take(2)?;
        let pair: [u8; 2] = bytes.try_into().map_err(|_| self.error("invalid AMF 16-bit value"))?;
        Ok(u16::from_be_bytes(pair))
    }

    fn u32(&mut self) -> Result<u32> {
        let bytes = self.take(4)?;
        let quad: [u8; 4] = bytes.try_into().map_err(|_| self.error("invalid AMF 32-bit value"))?;
        Ok(u32::from_be_bytes(quad))
    }

    fn string(&mut self, size: usize) -> Result<String> {
        let start = self.position;
        let bytes = self.take(size)?;
        let value = std::str::from_utf8(bytes)
            .map_err(|_| Error::Malformed(Malformed::new(start as u64, "AMF string is not UTF-8")))?;
        Ok(value.to_owned())
    }

    fn error(&self, reason: &'static str) -> Error {
        Error::Malformed(Malformed::new(self.position as u64, reason))
    }
}

/// Parses a script tag body containing the AMF string `onMetaData` and its object value.
pub fn parse_on_metadata(data: &[u8]) -> Result<AmfValue> {
    if data.len() > MAX_AMF_BYTES {
        return Err(Malformed::new(0, "AMF script tag exceeds limit").into());
    }
    let mut reader = Reader { data, position: 0 };
    let marker = reader.u8()?;
    if marker != 2 {
        return Err(reader.error("FLV script event is not an AMF string"));
    }
    let event_len = usize::from(reader.u16()?);
    if reader.string(event_len)? != "onMetaData" {
        return Err(reader.error("FLV script event is not onMetaData"));
    }
    let root_key = None;
    let root = read_container_or_value(&mut reader, root_key)?;
    let mut stack = Vec::new();
    match root {
        Parsed::Value(_) => return Err(reader.error("onMetaData value is not an object")),
        Parsed::Frame(frame) => stack.push(frame),
    }
    let mut total_items = 0usize;
    loop {
        let Some(frame) = stack.last_mut() else {
            return Err(reader.error("empty AMF stack"));
        };
        if frame.is_complete() {
            let completed = stack.pop().ok_or_else(|| reader.error("empty AMF stack"))?;
            let key = completed.key.clone();
            let value = completed.into_value();
            if let Some(parent) = stack.last_mut() {
                insert(parent, key, value, &reader)?;
                continue;
            }
            if reader.position != data.len() {
                return Err(reader.error("trailing bytes after onMetaData"));
            }
            return Ok(value);
        }
        let key = next_key(frame, &mut reader)?;
        let Some(key) = key else {
            let completed = stack.pop().ok_or_else(|| reader.error("empty AMF stack"))?;
            let key = completed.key.clone();
            let value = completed.into_value();
            if stack.is_empty() {
                if reader.position != data.len() {
                    return Err(reader.error("trailing bytes after onMetaData"));
                }
                return Ok(value);
            }
            let parent = stack.last_mut().ok_or_else(|| reader.error("empty AMF parent"))?;
            insert(parent, key, value, &reader)?;
            continue;
        };
        total_items = total_items
            .checked_add(1)
            .ok_or_else(|| reader.error("AMF item count overflow"))?;
        if total_items > MAX_AMF_ITEMS {
            return Err(reader.error("AMF item count exceeds limit"));
        }
        match read_container_or_value(&mut reader, Some(key.clone()))? {
            Parsed::Value(value) => {
                let parent = stack.last_mut().ok_or_else(|| reader.error("empty AMF parent"))?;
                insert(parent, Some(key), value, &reader)?;
            }
            Parsed::Frame(child) => {
                if stack.len() >= MAX_AMF_DEPTH {
                    return Err(reader.error("AMF nesting depth exceeds limit"));
                }
                stack.push(child);
            }
        }
    }
}

enum Parsed {
    Value(AmfValue),
    Frame(Frame),
}

fn read_container_or_value(reader: &mut Reader<'_>, key: Option<String>) -> Result<Parsed> {
    let marker = reader.u8()?;
    match marker {
        0 => {
            let bytes = reader.take(8)?;
            let bits = u64::from_be_bytes(bytes.try_into().map_err(|_| reader.error("truncated AMF number"))?);
            Ok(Parsed::Value(AmfValue::Number(f64::from_bits(bits))))
        }
        1 => Ok(Parsed::Value(AmfValue::Boolean(reader.u8()? != 0))),
        2 => {
            let length = usize::from(reader.u16()?);
            Ok(Parsed::Value(AmfValue::String(reader.string(length)?)))
        }
        3 => Ok(Parsed::Frame(Frame::new(ContainerKind::Object, key))),
        5 | 6 | 13 => Ok(Parsed::Value(AmfValue::Null)),
        8 => {
            let count = usize::try_from(reader.u32()?).map_err(|_| reader.error("AMF ECMA array size out of range"))?;
            if count > MAX_AMF_ITEMS {
                return Err(reader.error("AMF ECMA array exceeds limit"));
            }
            Ok(Parsed::Frame(Frame::new(ContainerKind::EcmaArray, key)))
        }
        10 => {
            let count = usize::try_from(reader.u32()?).map_err(|_| reader.error("AMF array size out of range"))?;
            if count > MAX_AMF_ITEMS {
                return Err(reader.error("AMF array exceeds limit"));
            }
            Ok(Parsed::Frame(Frame::new(ContainerKind::Array(count), key)))
        }
        12 => {
            let length =
                usize::try_from(reader.u32()?).map_err(|_| reader.error("AMF long string size out of range"))?;
            if length > MAX_AMF_BYTES {
                return Err(reader.error("AMF string exceeds limit"));
            }
            Ok(Parsed::Value(AmfValue::String(reader.string(length)?)))
        }
        _ => Err(reader.error("unsupported AMF type")),
    }
}

fn next_key(frame: &mut Frame, reader: &mut Reader<'_>) -> Result<Option<String>> {
    match frame.kind {
        ContainerKind::Array(remaining) => {
            if remaining == 0 {
                return Ok(None);
            }
            if let ContainerKind::Array(left) = &mut frame.kind {
                *left = left.saturating_sub(1);
            }
            Ok(Some(String::new()))
        }
        ContainerKind::Object | ContainerKind::EcmaArray => {
            if frame.items >= MAX_AMF_ITEMS {
                return Err(reader.error("AMF object exceeds limit"));
            }
            let length = usize::from(reader.u16()?);
            if length == 0 {
                let marker = reader.u8()?;
                if marker == 9 {
                    return Ok(None);
                }
                return Err(reader.error("invalid AMF object terminator"));
            }
            let key = reader.string(length)?;
            Ok(Some(key))
        }
    }
}

fn insert(frame: &mut Frame, key: Option<String>, value: AmfValue, reader: &Reader<'_>) -> Result<()> {
    match frame.kind {
        ContainerKind::Array(_) => frame.values.push(value),
        ContainerKind::Object | ContainerKind::EcmaArray => {
            let key = key.ok_or_else(|| reader.error("AMF object property has no key"))?;
            frame.fields.push((key, value));
            frame.items = frame.items.saturating_add(1);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn fixture_metadata() -> AmfValue {
        let data = include_bytes!("../tests/fixtures/flv/flv_keyframe_index.flv");
        let tag_size = (usize::from(data[14]) << 16) | (usize::from(data[15]) << 8) | usize::from(data[16]);
        let body = data.get(24..24 + tag_size).expect("metadata tag body");
        parse_on_metadata(body).expect("metadata parsed")
    }

    #[test]
    fn reads_ffprobe_metadata_and_keyframe_arrays() {
        let metadata = fixture_metadata();
        assert_eq!(metadata.get("duration"), Some(&AmfValue::Number(0.328)));
        assert_eq!(metadata.get("width"), Some(&AmfValue::Number(64.0)));
        assert_eq!(metadata.get("height"), Some(&AmfValue::Number(36.0)));
        assert_eq!(metadata.get("lastkeyframelocation"), Some(&AmfValue::Number(1177.0)));
        let keyframes = metadata.get("keyframes").expect("keyframes object");
        let times = keyframes.get("times").expect("times array");
        let positions = keyframes.get("filepositions").expect("filepositions array");
        assert_eq!(times, &AmfValue::Array(vec![AmfValue::Number(0.128)]));
        assert_eq!(positions, &AmfValue::Array(vec![AmfValue::Number(1230.0)]));
    }

    #[test]
    fn truncated_and_hostile_depth_data_returns_error() {
        let data = include_bytes!("../tests/fixtures/flv/flv_keyframe_index.flv");
        for length in 0..32 {
            let _ = parse_on_metadata(&data[24..(24 + length).min(data.len())]);
        }
        let mut deep = vec![2, 0, 10];
        deep.extend_from_slice(b"onMetaData");
        for _ in 0..MAX_AMF_DEPTH + 2 {
            deep.push(3);
            deep.extend_from_slice(&[0, 1, b'x']);
        }
        deep.push(5);
        assert!(parse_on_metadata(&deep).is_err());
    }

    proptest! {
        #[test]
        fn random_amf_never_panics(data in proptest::collection::vec(any::<u8>(), 0..2048)) {
            let _ = parse_on_metadata(&data);
        }
    }
}
