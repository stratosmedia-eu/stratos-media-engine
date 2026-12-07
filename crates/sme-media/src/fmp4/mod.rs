// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fragmented MP4 writers (ISO/IEC 14496-12, CMAF-style segments as HLS uses them): the file type boxes
//! ([`write_ftyp`], [`write_styp`]), the initialisation `moov` ([`init::write_init`]) and movie fragments
//! ([`fragment::write_moof`], [`fragment::write_mdat_header`]). The writers take plain values (samples with sizes and
//! flags, the raw sample entry bytes of the source) and return byte vectors; they never read a file, so a hostile input
//! file can only reach them through values the caller has parsed and checked. Sizes that do not fit the box size
//! field are errors, never wrapped.

pub mod fragment;
pub mod init;
mod write;

pub use write::{WriteError, write_ftyp, write_styp};
