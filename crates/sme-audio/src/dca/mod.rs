// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2016 foo86
// Copyright (c) Stratos Contributors. Modified: ported to Rust, 2026-11-06.
// Derived from: ffmpeg/libavcodec/dcadec.c @ 1041abdc962f
//! The DTS Coherent Acoustics core decoder (FFmpeg's `dca` decoder without extensions, float output), a source for
//! the audio transcode lines. Only the core substream is decoded; frames that need an extension (XCH, XXCH, X96, XBR,
//! XLL, LBR), a rate above 48 kHz or a bit stream layout other than big-endian 16-bit words give an error, and the
//! caller falls back to FFmpeg. Only FFmpeg's portable C code is ported, no assembly or SIMD.

mod arr;
mod bits;
mod core;
mod dsp;
mod store;
mod tables;
mod vlc;

pub use self::core::Frame;

use std::fmt;

/// Why a packet was not decoded: it is damaged, or it needs a tool this port does not have. The reason is a short fixed
/// text; the message never echoes file content.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DcaError {
    /// What was wrong.
    pub reason: &'static str,
}

impl DcaError {
    pub(crate) fn new(reason: &'static str) -> Self {
        Self { reason }
    }
}

impl fmt::Display for DcaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "DTS: {}", self.reason)
    }
}

impl std::error::Error for DcaError {}

/// The coding tools a frame used. The engine serves only the combinations it has compared with FFmpeg's output.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Features(u32);

impl Features {
    /// Quantization indices with Huffman codes.
    pub const HUFFMAN: Self = Self(1 << 0);
    /// Quantization indices in block codes.
    pub const BLOCK_CODES: Self = Self(1 << 1);
    /// Samples coded without further encoding.
    pub const RAW_SAMPLES: Self = Self(1 << 2);
    /// High frequency subbands from the vector quantization table.
    pub const VQ_HIGH_FREQUENCY: Self = Self(1 << 3);
    /// Joint intensity coding of subbands.
    pub const JOINT_INTENSITY: Self = Self(1 << 4);
    /// ADPCM prediction in some subband.
    pub const ADPCM: Self = Self(1 << 5);
    /// A transient (two scale factors in a subframe).
    pub const TRANSIENT: Self = Self(1 << 6);
    /// The LFE channel at a decimation of 128.
    pub const LFE_128: Self = Self(1 << 7);
    /// The LFE channel at a decimation of 64.
    pub const LFE_64: Self = Self(1 << 8);
    /// Front or surround sum/difference channels.
    pub const SUM_DIFFERENCE: Self = Self(1 << 9);
    /// The non-perfect-reconstruction filter bank.
    pub const NONPERFECT_FILTER: Self = Self(1 << 10);

    /// No tool.
    pub const fn empty() -> Self {
        Self(0)
    }

    /// Adds the tools of `other`.
    pub(crate) fn insert(&mut self, other: Self) {
        self.0 |= other.0;
    }

    /// Whether every tool of `other` is in this set.
    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    /// The tools of this set that are not in `allowed`.
    pub const fn without(self, allowed: Self) -> Self {
        Self(self.0 & !allowed.0)
    }

    /// Whether no tool is in the set.
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// The union of two sets.
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

/// The decoder: feed it the core frames of a stream in order.
#[derive(Debug)]
pub struct DcaDecoder {
    core: self::core::Core,
}

impl DcaDecoder {
    /// Creates a decoder with empty history.
    ///
    /// # Errors
    /// If the synthesis transform cannot be built (never, for the fixed sizes used).
    pub fn new() -> Result<Self, DcaError> {
        Ok(Self {
            core: self::core::Core::new()?,
        })
    }

    /// Decodes one packet, which holds one core frame in big-endian 16-bit words (`7FFE8001`).
    ///
    /// # Errors
    /// For a damaged frame, or one that needs a tool the port does not have (see the module docs).
    pub fn decode(&mut self, packet: &[u8]) -> Result<Frame, DcaError> {
        self.core.decode(packet)
    }

    /// Forgets the history of earlier frames (`avcodec_flush_buffers`).
    pub fn flush(&mut self) {
        self.core.flush();
    }
}
