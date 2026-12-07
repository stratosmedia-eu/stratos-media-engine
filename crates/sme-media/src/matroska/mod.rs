// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Matroska and WebM: the EBML reader ([`ebml`]), the element table ([`elements`]), and the
//! probe on top of them ([`probe`]).

pub mod attachments;
/// Reads Matroska block-addition mappings and Dolby Vision configuration records.
pub mod block_additions;
/// Parses Matroska mastering-display and content-light HDR metadata.
pub mod colour_hdr;
pub(crate) mod content_encoding;
pub mod cues;
pub mod ebml;
pub mod elements;
/// Restores per-track Matroska header-stripping compression settings.
pub mod header_strip;
pub mod packet_payloads;
pub mod probe;
pub mod probe_score;
pub mod tags;
