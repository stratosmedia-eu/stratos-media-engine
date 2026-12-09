// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Audio codecs, transforms and filters for Stratos Media Engine (`E-20`, `AUD-01`).
//!
//! Holds the native Rust ports of the audio decoders and encoders (`ac3`, `aac_enc`, `dca`), their shared MDCT (`tx`)
//! and Lagged Fibonacci PRNG (`lfg`, `md5`), the 5.1-to-stereo downmix rematrix (`rematrix`) and the linear `volume`
//! gain filter (`volume`). Container demuxers, muxers and probes live in `sme-media`, which depends on this crate.

#![forbid(unsafe_code)]
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used, clippy::panic))]
// Untrusted bitstream bytes: every parser, decoder and encoder uses `.get(..)` and checked arithmetic; direct `[i]` is denied.
#![cfg_attr(not(test), deny(clippy::indexing_slicing))]

pub mod aac_dec;
pub mod aac_enc;
pub mod ac3;
mod crc;
pub mod dca;
pub mod flac;
pub mod lfg;
pub mod md5;
pub mod mlp;
pub mod mp3;
pub mod rematrix;
pub mod resample;
pub mod tx;
pub mod volume;
