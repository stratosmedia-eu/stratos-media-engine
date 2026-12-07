// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Stream specifiers (`v:0`, `a:m:language:eng`, `3`) as typed values: the subset of CLI-R2 §8; anything else is an
//! error, never a guess.

use std::fmt;

/// The media type letter of a stream specifier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamType {
    /// `v`: video.
    Video,
    /// `V`: video without attached pictures.
    VideoNoAttachedPictures,
    /// `a`: audio.
    Audio,
    /// `s`: subtitle.
    Subtitle,
    /// `d`: data.
    Data,
    /// `t`: attachment.
    Attachment,
}

impl StreamType {
    fn from_letter(letter: &str) -> Option<Self> {
        match letter {
            "v" => Some(Self::Video),
            "V" => Some(Self::VideoNoAttachedPictures),
            "a" => Some(Self::Audio),
            "s" => Some(Self::Subtitle),
            "d" => Some(Self::Data),
            "t" => Some(Self::Attachment),
            _ => None,
        }
    }
}

/// A stream specifier in the CLI-01 subset (CLI-R2 §8 `StreamSpec`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamSpec {
    /// A plain stream index (`3`).
    Index(u32),
    /// A media type (`a`).
    Type(StreamType),
    /// A media type and the index among streams of that type (`v:0`).
    TypeIndex(StreamType, u32),
    /// A metadata tag, with an optional value (`m:language:eng`).
    Metadata {
        /// Tag key.
        key: String,
        /// Tag value; `None` matches any value.
        value: Option<String>,
    },
    /// A media type and a metadata tag (`a:m:language:eng`).
    TypeMetadata(StreamType, String, Option<String>),
}

/// Why a specifier is not accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpecError {
    /// The specifier text as given.
    pub text: String,
}

impl fmt::Display for SpecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "stream specifier outside the supported subset: {:?}", self.text)
    }
}

impl std::error::Error for SpecError {}

fn index(text: &str) -> Option<u32> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

fn tag(key: &str, value: &[&str]) -> Option<(String, Option<String>)> {
    if key.is_empty() || value.iter().any(|part| part.is_empty()) {
        return None;
    }
    Some((
        key.to_owned(),
        if value.is_empty() { None } else { Some(value.join(":")) },
    ))
}

impl StreamSpec {
    /// Parses a specifier without its leading colon (`v:0`). Program, group, id and disposition forms
    /// (`p:`, `g:`, `#`, `i:`, `disp:`, `u`) are not in the subset and give an error.
    pub fn parse(text: &str) -> Result<Self, SpecError> {
        let err = || SpecError { text: text.to_owned() };
        let parts: Vec<&str> = text.split(':').collect();
        match parts.as_slice() {
            [one] => {
                if let Some(n) = index(one) {
                    return Ok(Self::Index(n));
                }
                StreamType::from_letter(one).map(Self::Type).ok_or_else(err)
            }
            ["m", key, value @ ..] => {
                let (key, value) = tag(key, value).ok_or_else(err)?;
                Ok(Self::Metadata { key, value })
            }
            [kind, rest @ ..] => {
                let kind = StreamType::from_letter(kind).ok_or_else(err)?;
                match rest {
                    [n] => index(n).map(|n| Self::TypeIndex(kind, n)).ok_or_else(err),
                    ["m", key, value @ ..] => {
                        let (key, value) = tag(key, value).ok_or_else(err)?;
                        Ok(Self::TypeMetadata(kind, key, value))
                    }
                    _ => Err(err()),
                }
            }
            [] => Err(err()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_index_and_type_and_type_index() {
        assert_eq!(StreamSpec::parse("3"), Ok(StreamSpec::Index(3)));
        assert_eq!(StreamSpec::parse("a"), Ok(StreamSpec::Type(StreamType::Audio)));
        assert_eq!(
            StreamSpec::parse("v:0"),
            Ok(StreamSpec::TypeIndex(StreamType::Video, 0))
        );
        assert_eq!(
            StreamSpec::parse("V:1"),
            Ok(StreamSpec::TypeIndex(StreamType::VideoNoAttachedPictures, 1))
        );
    }

    #[test]
    fn parse_metadata_forms_keep_key_and_value() {
        assert_eq!(
            StreamSpec::parse("m:language:eng"),
            Ok(StreamSpec::Metadata {
                key: "language".into(),
                value: Some("eng".into())
            })
        );
        assert_eq!(
            StreamSpec::parse("a:m:language"),
            Ok(StreamSpec::TypeMetadata(StreamType::Audio, "language".into(), None))
        );
    }

    #[test]
    fn parse_outside_subset_is_an_error() {
        for text in [
            "",
            "disp:default",
            "g:0",
            "p:1:v",
            "#5",
            "i:5",
            "u",
            "x",
            "v:x",
            "v:0:1",
            "m:",
            "0?x",
            "-1",
            "99999999999",
        ] {
            assert!(StreamSpec::parse(text).is_err(), "{text:?} should be refused");
        }
    }
}
