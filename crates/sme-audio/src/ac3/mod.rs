// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The AC-3 / E-AC-3 codec family in Rust (E-08, AC3-01): the pieces the decoders and encoders share. Ported from
//! FFmpeg's `libavcodec/ac3*.c` (LGPL-2.1-or-later) with provenance in each file; the transform lives in [`crate::tx`].
//!
//! - [`defs`], [`tab`], [`eac3_data`], [`bit_alloc_tab`]: constants and the tables from the specification;
//! - [`bit_alloc`]: the bit allocation (power spectral density, masking curve);
//! - [`header`]: the complete frame header (sync information and bit stream information) of AC-3 and E-AC-3;
//! - [`dsp`]: the plain-Rust bodies of `libavcodec/ac3dsp.c` (SIMD later, with a benchmark).
//!
//! `crate::ac3_header` stays the probe's own light reader of the sync header; [`header`] is the codec's, and a test
//! checks that both agree on every field they share.

use std::fmt;

/// An invalid argument or data for one of the AC-3 routines: a range outside the tables, a segment list that does not
/// fit, a buffer that is too short. A short fixed text, never a copy of the data (security.md).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ac3Error {
    /// What was wrong.
    pub reason: &'static str,
}

impl Ac3Error {
    /// Creates the error.
    pub const fn new(reason: &'static str) -> Self {
        Self { reason }
    }
}

impl fmt::Display for Ac3Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid AC-3 data: {}", self.reason)
    }
}

impl std::error::Error for Ac3Error {}

pub mod bit_alloc;
pub mod bit_alloc_tab;
pub mod bits;
pub mod dec_data;
pub mod decoder;
pub mod defs;
pub mod dsp;
pub mod eac3_data;
pub mod encoder;
pub mod header;
pub mod kbd;
pub mod tab;
