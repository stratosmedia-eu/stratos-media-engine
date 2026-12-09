// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2000, 2001 Fabrice Bellard
// Copyright (c) 2001, 2002 Fabrice Bellard
// Copyright (c) 2002-2004 Michael Niedermayer <michaelni@gmx.at>
// Copyright (c) 2010 Loren Merritt
// Copyright (c) Stratos Contributors. Modified: decode bounded Layer III spectral Huffman codes in Rust.
// Derived from: ffmpeg/libavcodec/mpegaudiodec_template.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/vlc.c @ 1041abdc962f

//! Layer III spectral pairs and count1 quadruples.

use super::huffman_tables::{LENGTHS, PAIR_MAP, QUAD_CODES, QUAD_LENGTHS, SYMBOLS, TABLE_SIZES};
use super::syntax::SAMPLES;
use crate::ac3::Ac3Error;
use crate::ac3::bits::BitReader;
use std::sync::LazyLock;

type Result<T> = std::result::Result<T, Ac3Error>;
const INVALID: Ac3Error = Ac3Error::new("invalid MPEG Layer III Huffman data");

#[derive(Default)]
struct Node {
    next: [usize; 2],
    symbol: Option<u8>,
}

struct Codebook(Vec<Node>);

impl Codebook {
    fn new() -> Self {
        Self(vec![Node::default()])
    }

    fn insert(&mut self, length: u8, code: u32, symbol: u8) -> Option<()> {
        let mut node = 0;
        for shift in (0..length).rev() {
            let branch = ((code >> shift) & 1) as usize;
            let fresh = self.0.len();
            let next = self.0.get_mut(node)?.next.get_mut(branch)?;
            if *next == 0 {
                *next = fresh;
                node = fresh;
                self.0.push(Node::default());
            } else {
                node = *next;
            }
        }
        self.0.get_mut(node)?.symbol = Some(symbol);
        Some(())
    }

    fn read(&self, bits: &mut BitReader<'_>, end: usize) -> Result<u8> {
        let mut node = self.0.first().ok_or(INVALID)?;
        for _ in 0..19 {
            if bits.position() >= end {
                return Err(INVALID);
            }
            let next = *node.next.get(usize::from(bits.flag()?)).ok_or(INVALID)?;
            if next == 0 {
                return Err(INVALID);
            }
            node = self.0.get(next).ok_or(INVALID)?;
            if let Some(symbol) = node.symbol {
                return Ok(symbol);
            }
        }
        Err(INVALID)
    }
}

static PAIRS: LazyLock<[Option<Codebook>; 15]> = LazyLock::new(|| {
    let mut at = 0;
    std::array::from_fn(|book| {
        let mut tree = Codebook::new();
        let end = at + TABLE_SIZES.get(book)?;
        let mut code = 0u64;
        for (&length, &symbol) in LENGTHS.get(at..end)?.iter().zip(SYMBOLS.get(at..end)?) {
            tree.insert(length, (code >> (32 - length)) as u32, symbol)?;
            code += 1 << (32 - length);
        }
        at = end;
        Some(tree)
    })
});

static QUADS: LazyLock<[Option<Codebook>; 2]> = LazyLock::new(|| {
    std::array::from_fn(|book| {
        let mut tree = Codebook::new();
        for (symbol, (&length, &code)) in QUAD_LENGTHS.get(book)?.iter().zip(QUAD_CODES.get(book)?).enumerate() {
            tree.insert(length, u32::from(code), symbol as u8)?;
        }
        Some(tree)
    })
});

fn signed_value(bits: &mut BitReader<'_>, escape: u32, raw: u8) -> Result<i16> {
    if raw == 0 {
        return Ok(0);
    }
    let mut magnitude = i16::from(raw);
    if raw == 15 {
        magnitude += bits.get(escape)? as i16;
    }
    Ok(if bits.flag()? { -magnitude } else { magnitude })
}

pub(super) fn spectrum(
    bits: &mut BitReader<'_>,
    end: usize,
    ends: [usize; 3],
    tables: [usize; 3],
    quad: usize,
) -> Result<[i16; SAMPLES]> {
    let mut values = [0; SAMPLES];
    let mut at = 0;
    for (end_sample, map) in ends.into_iter().zip(tables) {
        let &[codebook, escape] = PAIR_MAP.get(map).ok_or(INVALID)?;
        let region = values.get_mut(at..end_sample).ok_or(INVALID)?;
        if codebook != 0 {
            let tree = PAIRS
                .get(usize::from(codebook) - 1)
                .and_then(Option::as_ref)
                .ok_or(INVALID)?;
            for pair in region.chunks_exact_mut(2) {
                let code = tree.read(bits, end)?;
                let [left, right] = pair else { return Err(INVALID) };
                *left = signed_value(bits, u32::from(escape), code >> 4)?;
                *right = signed_value(bits, u32::from(escape), code & 15)?;
                if bits.position() > end {
                    return Err(INVALID);
                }
            }
        }
        at = end_sample;
    }
    let tree = QUADS.get(quad).and_then(Option::as_ref).ok_or(INVALID)?;
    'groups: for group in values.get_mut(at..).ok_or(INVALID)?.chunks_exact_mut(4) {
        let mut next = bits.clone();
        let Ok(code) = tree.read(&mut next, end) else { break };
        let mut tuple = [0; 4];
        for (index, value) in tuple.iter_mut().enumerate() {
            if code & (8 >> index) != 0 {
                if next.position() >= end {
                    break 'groups;
                }
                *value = if next.flag()? { -1 } else { 1 };
            }
        }
        group.copy_from_slice(&tuple);
        *bits = next;
    }
    bits.skip(end.checked_sub(bits.position()).ok_or(INVALID)?)?;
    Ok(values)
}
