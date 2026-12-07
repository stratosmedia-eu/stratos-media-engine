// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The element table of the walker: the 31 elements of `corpus/golden/specs/ebml-elements.json` (PROBE-03-elements.md),
//! with the ID as written (length marker kept, so `0x1A45DFA3` is the EBML header), the type and the parent. Master
//! elements of the table are the ones the walker descends into; every other ID is a leaf the walker steps over.
//! A test compares this table with the JSON file, so the two cannot drift apart.

/// The data type of an element.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Holds other elements.
    Master,
    /// Unsigned integer, 1 to 8 bytes.
    Uint,
    /// IEEE float, 4 or 8 bytes.
    Float,
    /// UTF-8 or ASCII text.
    String,
    /// Opaque bytes.
    Binary,
}

/// One row of the element table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ElementInfo {
    /// The ID with its length marker.
    pub id: u32,
    /// The name in the Matroska specification.
    pub name: &'static str,
    /// The data type.
    pub kind: Kind,
    /// The ID of the parent master element, `None` at the top level.
    pub parent: Option<u32>,
}

/// IDs the probe reads that are not in the table (they are leaves or masters read with [`super::ebml::children`]).
pub mod id {
    /// `Language` (TrackEntry, ISO 639-2 code).
    pub const LANGUAGE: u32 = 0x22B59C;
    /// `LanguageBCP47` (TrackEntry).
    pub const LANGUAGE_BCP47: u32 = 0x22B59D;
    /// `Name` (TrackEntry).
    pub const NAME: u32 = 0x536E;
    /// `FlagEnabled` (TrackEntry).
    pub const FLAG_ENABLED: u32 = 0xB9;
    /// `FlagForced` is in the table; `FlagHearingImpaired`, `FlagVisualImpaired`, `FlagOriginal`, `FlagCommentary` are not.
    pub const FLAG_HEARING_IMPAIRED: u32 = 0x55AB;
    /// `FlagVisualImpaired` (TrackEntry).
    pub const FLAG_VISUAL_IMPAIRED: u32 = 0x55AC;
    /// `FlagOriginal` (TrackEntry).
    pub const FLAG_ORIGINAL: u32 = 0x55AE;
    /// `FlagCommentary` (TrackEntry).
    pub const FLAG_COMMENTARY: u32 = 0x55AF;
    /// `SamplingFrequency` (Audio).
    pub const SAMPLING_FREQUENCY: u32 = 0xB5;
    /// `OutputSamplingFrequency` (Audio).
    pub const OUTPUT_SAMPLING_FREQUENCY: u32 = 0x78B5;
    /// `Channels` (Audio).
    pub const CHANNELS: u32 = 0x9F;
    /// `BitDepth` (Audio).
    pub const BIT_DEPTH: u32 = 0x6264;
    /// `DisplayWidth` (Video).
    pub const DISPLAY_WIDTH: u32 = 0x54B0;
    /// `DisplayHeight` (Video).
    pub const DISPLAY_HEIGHT: u32 = 0x54BA;
    /// `FlagInterlaced` (Video).
    pub const FLAG_INTERLACED: u32 = 0x9A;
    /// `Colour` (Video, master).
    pub const COLOUR: u32 = 0x55B0;
    /// `CodecDelay` (TrackEntry, nanoseconds, Opus pre-skip).
    pub const CODEC_DELAY: u32 = 0x56AA;
    /// `SeekPreRoll` (TrackEntry, nanoseconds).
    pub const SEEK_PRE_ROLL: u32 = 0x56BB;
    /// `Void` (anywhere).
    pub const VOID: u32 = 0xEC;
    /// `CRC-32` (anywhere).
    pub const CRC32: u32 = 0xBF;
}

/// The element table, in the order of the JSON file.
pub const ELEMENTS: [ElementInfo; 31] = [
    ElementInfo {
        id: 0x1A45DFA3,
        name: "EBML",
        kind: Kind::Master,
        parent: None,
    },
    ElementInfo {
        id: 0x4282,
        name: "DocType",
        kind: Kind::String,
        parent: Some(0x1A45DFA3),
    },
    ElementInfo {
        id: 0x18538067,
        name: "Segment",
        kind: Kind::Master,
        parent: None,
    },
    ElementInfo {
        id: 0x114D9B74,
        name: "SeekHead",
        kind: Kind::Master,
        parent: Some(0x18538067),
    },
    ElementInfo {
        id: 0x1549A966,
        name: "Info",
        kind: Kind::Master,
        parent: Some(0x18538067),
    },
    ElementInfo {
        id: 0x2AD7B1,
        name: "TimestampScale",
        kind: Kind::Uint,
        parent: Some(0x1549A966),
    },
    ElementInfo {
        id: 0x4489,
        name: "Duration",
        kind: Kind::Float,
        parent: Some(0x1549A966),
    },
    ElementInfo {
        id: 0x1654AE6B,
        name: "Tracks",
        kind: Kind::Master,
        parent: Some(0x18538067),
    },
    ElementInfo {
        id: 0xAE,
        name: "TrackEntry",
        kind: Kind::Master,
        parent: Some(0x1654AE6B),
    },
    ElementInfo {
        id: 0xD7,
        name: "TrackNumber",
        kind: Kind::Uint,
        parent: Some(0xAE),
    },
    ElementInfo {
        id: 0x73C5,
        name: "TrackUID",
        kind: Kind::Uint,
        parent: Some(0xAE),
    },
    ElementInfo {
        id: 0x83,
        name: "TrackType",
        kind: Kind::Uint,
        parent: Some(0xAE),
    },
    ElementInfo {
        id: 0x88,
        name: "FlagDefault",
        kind: Kind::Uint,
        parent: Some(0xAE),
    },
    ElementInfo {
        id: 0x55AA,
        name: "FlagForced",
        kind: Kind::Uint,
        parent: Some(0xAE),
    },
    ElementInfo {
        id: 0x23E383,
        name: "DefaultDuration",
        kind: Kind::Uint,
        parent: Some(0xAE),
    },
    ElementInfo {
        id: 0x86,
        name: "CodecID",
        kind: Kind::String,
        parent: Some(0xAE),
    },
    ElementInfo {
        id: 0x63A2,
        name: "CodecPrivate",
        kind: Kind::Binary,
        parent: Some(0xAE),
    },
    ElementInfo {
        id: 0xE0,
        name: "Video",
        kind: Kind::Master,
        parent: Some(0xAE),
    },
    ElementInfo {
        id: 0xB0,
        name: "PixelWidth",
        kind: Kind::Uint,
        parent: Some(0xE0),
    },
    ElementInfo {
        id: 0xBA,
        name: "PixelHeight",
        kind: Kind::Uint,
        parent: Some(0xE0),
    },
    ElementInfo {
        id: 0xE1,
        name: "Audio",
        kind: Kind::Master,
        parent: Some(0xAE),
    },
    ElementInfo {
        id: 0x41E4,
        name: "BlockAdditionMapping",
        kind: Kind::Master,
        parent: Some(0xAE),
    },
    ElementInfo {
        id: 0x1C53BB6B,
        name: "Cues",
        kind: Kind::Master,
        parent: Some(0x18538067),
    },
    ElementInfo {
        id: 0xBB,
        name: "CuePoint",
        kind: Kind::Master,
        parent: Some(0x1C53BB6B),
    },
    ElementInfo {
        id: 0x1043A770,
        name: "Chapters",
        kind: Kind::Master,
        parent: Some(0x18538067),
    },
    ElementInfo {
        id: 0x1254C367,
        name: "Tags",
        kind: Kind::Master,
        parent: Some(0x18538067),
    },
    ElementInfo {
        id: 0x1F43B675,
        name: "Cluster",
        kind: Kind::Master,
        parent: Some(0x18538067),
    },
    ElementInfo {
        id: 0xE7,
        name: "Timestamp",
        kind: Kind::Uint,
        parent: Some(0x1F43B675),
    },
    ElementInfo {
        id: 0xA3,
        name: "SimpleBlock",
        kind: Kind::Binary,
        parent: Some(0x1F43B675),
    },
    ElementInfo {
        id: 0xA0,
        name: "BlockGroup",
        kind: Kind::Master,
        parent: Some(0x1F43B675),
    },
    ElementInfo {
        id: 0xA1,
        name: "Block",
        kind: Kind::Binary,
        parent: Some(0xA0),
    },
];

/// Finds the table row of an ID.
pub fn lookup(id: u32) -> Option<&'static ElementInfo> {
    ELEMENTS.iter().find(|e| e.id == id)
}

/// True for IDs of the table that hold other elements (the walker descends into them).
pub fn is_master(id: u32) -> bool {
    lookup(id).is_some_and(|e| e.kind == Kind::Master)
}

/// The name of an ID, or `None` when it is not in the table.
pub fn name(id: u32) -> Option<&'static str> {
    lookup(id).map(|e| e.name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lookup_known_and_unknown_ids() {
        assert_eq!(name(0x1A45DFA3), Some("EBML"));
        assert_eq!(name(0xAE), Some("TrackEntry"));
        assert_eq!(name(0x22B59C), None);
        assert!(is_master(0x18538067));
        assert!(!is_master(0xD7));
    }

    #[test]
    fn ids_are_unique_and_parents_are_masters_of_the_table() {
        for (i, e) in ELEMENTS.iter().enumerate() {
            assert!(ELEMENTS[i + 1..].iter().all(|o| o.id != e.id), "{}", e.name);
            if let Some(p) = e.parent {
                assert!(is_master(p), "{} has a parent that is not a master", e.name);
            }
        }
    }
}
