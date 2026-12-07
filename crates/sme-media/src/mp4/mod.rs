// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! MP4/MOV (ISO base media file format, ISO/IEC 14496-12): box headers and the box tree.

pub mod boxes;
pub mod chan;
mod chan_tags;
pub mod clap;
pub mod cover;
pub mod ddts;
pub mod details;
pub mod dfla;
pub mod fragment_samples;
pub mod hdr_boxes;
pub mod lpcm;
/// QuickTime and packed ISO 639 language codes stored in MP4 `mdhd` boxes.
pub mod mac_language;
pub mod probe;
pub mod samples;
pub mod tags;

#[cfg(test)]
mod elst_rules;
