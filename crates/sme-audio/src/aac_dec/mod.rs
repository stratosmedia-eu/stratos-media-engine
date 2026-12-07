// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2005-2006 Oded Shimon ( ods15 ods15 dyndns org )
// Copyright (c) 2006-2007 Maxim Gavrilov ( maxim.gavrilov gmail com )
// Copyright (c) 2008-2013 Alex Converse <alex.converse@gmail.com>
// Copyright (c) Stratos Contributors. Modified: bounded raw AAC-LC blocks with scalar float PCM, AUD-02a.
// Derived from: jellyfin-ffmpeg/libavcodec/aac/aacdec.c @ 7250de8375a4

//! Native AAC-LC raw data blocks with 1024-sample long transforms and eight 128-sample short transforms.

mod frame;
mod spectral;
mod synthesis;

use crate::aac_enc::Tables;
use crate::ac3::bits::BitReader;
use frame::Channel;
use synthesis::{Overlap, Transforms};

/// Maximum size of one bounded AAC-LC raw block.
pub const MAX_FRAME_BYTES: usize = 8192;
const MAX_ELEMENTS: usize = 32;
const SEED: u32 = 0x1f2e_3d4c;
const SCE: u8 = 0;
const CPE: u8 = 1;
const LFE: u8 = 3;
const SAMPLE_RATES: [u32; 13] = [
    96_000, 88_200, 64_000, 48_000, 44_100, 32_000, 24_000, 22_050, 16_000, 12_000, 11_025, 8000, 7350,
];

#[derive(Clone, Copy, PartialEq, Eq)]
struct Element {
    kind: u8,
    tag: u8,
}

impl Element {
    const fn new(kind: u8, tag: u8) -> Self {
        Self { kind, tag }
    }

    fn channels(self) -> usize {
        if self.kind == CPE { 2 } else { 1 }
    }
}

fn configuration(config: u8) -> Option<Vec<Element>> {
    let center = Element::new(SCE, 0);
    let front = Element::new(CPE, 0);
    let surround = Element::new(CPE, 1);
    let lfe = Element::new(LFE, 0);
    Some(match config {
        0 => Vec::new(),
        1 => vec![center],
        2 => vec![front],
        3 => vec![front, center],
        4 => vec![front, center, Element::new(SCE, 1)],
        5 => vec![front, center, surround],
        6 => vec![front, center, lfe, surround],
        _ => return None,
    })
}

fn align(bits: &mut BitReader<'_>) -> Option<()> {
    bits.skip((8 - bits.position() % 8) % 8).ok()
}

fn program_config(bits: &mut BitReader<'_>, rate: usize) -> Option<Vec<Element>> {
    if bits.get(2).ok()? != 1 || bits.get(4).ok()? as usize != rate {
        return None;
    }
    let front = bits.get(4).ok()?;
    let side = bits.get(4).ok()?;
    let back = bits.get(4).ok()?;
    let lfe = bits.get(2).ok()?;
    let associated = bits.get(3).ok()? as usize;
    let coupling = bits.get(4).ok()?;
    if !(1..=2).contains(&front) || side + back > 1 || lfe > 1 || coupling != 0 {
        return None;
    }
    for size in [4, 4, 3] {
        if bits.flag().ok()? {
            bits.skip(size).ok()?;
        }
    }
    let front = (0..front)
        .map(|_| Some(Element::new(u8::from(bits.flag().ok()?), bits.get(4).ok()? as u8)))
        .collect::<Option<Vec<_>>>()?;
    let mut layout = match front.as_slice() {
        [only] => vec![*only],
        [a, b] if a.kind != b.kind => {
            if a.kind == CPE {
                vec![*a, *b]
            } else {
                vec![*b, *a]
            }
        }
        _ => return None,
    };
    let surround = if side + back == 1 {
        let kind = u8::from(bits.flag().ok()?);
        Some(Element::new(kind, bits.get(4).ok()? as u8))
    } else {
        None
    };
    if lfe == 1 {
        layout.push(Element::new(LFE, bits.get(4).ok()? as u8));
    }
    if let Some(surround) = surround {
        layout.push(surround);
    }
    bits.skip(associated * 4).ok()?;
    align(bits)?;
    let comment = bits.get(8).ok()? as usize;
    bits.skip(comment * 8).ok()?;
    let channels: usize = layout.iter().map(|element| element.channels()).sum();
    let kinds = layout.iter().map(|element| element.kind);
    let canonical = match channels {
        1 => kinds.eq([SCE]),
        2 => kinds.eq([CPE]),
        3 => kinds.eq([CPE, SCE]),
        4 => kinds.eq([CPE, SCE, SCE]),
        5 => kinds.eq([CPE, SCE, CPE]),
        6 => kinds.eq([CPE, SCE, LFE, CPE]),
        _ => false,
    };
    if !canonical
        || layout
            .iter()
            .enumerate()
            .any(|(i, item)| layout.iter().take(i).any(|other| other == item))
    {
        return None;
    }
    Some(layout)
}

fn ancillary(bits: &mut BitReader<'_>) -> Option<()> {
    let aligned = bits.flag().ok()?;
    let mut size = bits.get(8).ok()? as usize;
    if size == 255 {
        size += bits.get(8).ok()? as usize;
    }
    if aligned {
        align(bits)?;
    }
    bits.skip(size * 8).ok()
}

fn fill(bits: &mut BitReader<'_>, mut size: usize) -> Option<()> {
    if size == 15 {
        size += bits.get(8).ok()? as usize;
        size -= 1;
    }
    if size == 0 {
        return Some(());
    }
    if !matches!(bits.get(4).ok()?, 0..=2) {
        return None;
    }
    bits.skip(8 * size - 4).ok()
}

/// The scalar LC decoder. Each successful packet contributes 1024 samples per channel in FFmpeg output channel order.
pub struct AacDecoder {
    rate: usize,
    layout: Vec<Element>,
    overlap: Vec<Overlap>,
    random: u32,
    tables: Tables,
    transforms: Transforms,
}

impl AacDecoder {
    /// Initialise the LC profile for an MPEG-4 sampling rate and channel configuration. Config zero requires a PCE.
    pub fn new(sample_rate: u32, channel_config: u8) -> Option<Self> {
        let rate = SAMPLE_RATES.iter().position(|&rate| rate == sample_rate)?;
        let layout = configuration(channel_config)?;
        Some(Self {
            rate,
            layout,
            overlap: Vec::new(),
            random: SEED,
            tables: Tables::new(),
            transforms: Transforms::new()?,
        })
    }

    /// Read one bounded raw LC block. Unsupported profiles, coupling and SBR/PS extensions return `None`.
    /// A rejected packet leaves overlap and noise state available to retry.
    pub fn decode(&mut self, data: &[u8]) -> Option<Vec<Vec<f32>>> {
        if data.is_empty() || data.len() > MAX_FRAME_BYTES {
            return None;
        }
        let mut bits = BitReader::new(data);
        let mut layout = self.layout.clone();
        let mut random = self.random;
        let mut slots: Vec<Option<Channel>> = (0..6).map(|_| None).collect();
        let mut finished = false;
        for _ in 0..MAX_ELEMENTS {
            let kind = bits.get(3).ok()? as u8;
            if kind == 7 {
                finished = true;
                break;
            }
            let tag = bits.get(4).ok()? as u8;
            match kind {
                SCE | CPE | LFE => {
                    let element = Element::new(kind, tag);
                    let at = layout.iter().position(|candidate| *candidate == element)?;
                    let channel = layout.iter().take(at).map(|element| element.channels()).sum::<usize>();
                    if slots.get(channel)?.is_some() {
                        return None;
                    }
                    if kind == CPE {
                        let (left, right) = Channel::pair(&mut bits, self.rate, &self.tables, &mut random)?;
                        *slots.get_mut(channel)? = Some(left);
                        *slots.get_mut(channel + 1)? = Some(right);
                    } else {
                        *slots.get_mut(channel)? =
                            Some(Channel::read(&mut bits, self.rate, None, &self.tables, &mut random)?);
                    }
                }
                4 => ancillary(&mut bits)?,
                5 => {
                    let program = program_config(&mut bits, self.rate)?;
                    if (!layout.is_empty() && layout != program) || slots.iter().any(Option::is_some) {
                        return None;
                    }
                    layout = program;
                }
                6 => fill(&mut bits, usize::from(tag))?,
                _ => return None,
            }
        }
        if !finished || bits.bits_left() > 7 || bits.get(bits.bits_left() as u32).ok()? != 0 || layout.is_empty() {
            return None;
        }
        let channels = layout.iter().map(|element| element.channels()).sum();
        let mut overlap = self.overlap.clone();
        overlap.resize_with(channels, Overlap::default);
        let pcm = overlap
            .iter_mut()
            .zip(slots)
            .map(|(state, channel)| {
                let mut channel = channel?;
                channel.apply_tns()?;
                self.transforms
                    .synthesize(&channel.coefficients, &channel.ics, state, &self.tables)
            })
            .collect::<Option<Vec<_>>>()?;
        if pcm.iter().flatten().any(|sample| !sample.is_finite()) {
            return None;
        }
        self.layout = layout;
        self.overlap = overlap;
        self.random = random;
        Some(pcm)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn random_input_is_bounded_and_transactional() {
        let mut decoder = AacDecoder::new(48_000, 2).unwrap();
        let mut random = 0xf13b_7738_u32;
        for length in 0..1024 {
            let mut data = vec![0; length];
            for byte in &mut data {
                random ^= random << 13;
                random ^= random >> 17;
                random ^= random << 5;
                *byte = random as u8;
            }
            let before = decoder.random;
            if let Some(pcm) = decoder.decode(&data) {
                assert_eq!(pcm.len(), 2);
                assert!(pcm.iter().all(|plane| plane.len() == 1024));
            } else {
                assert_eq!(decoder.random, before);
            }
        }
    }
}
