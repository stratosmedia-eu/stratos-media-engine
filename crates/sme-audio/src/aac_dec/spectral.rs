// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2005-2006 Oded Shimon ( ods15 ods15 dyndns org )
// Copyright (c) 2006-2007 Maxim Gavrilov ( maxim.gavrilov gmail com )
// Copyright (c) 2008-2013 Alex Converse <alex.converse@gmail.com>
// Copyright (c) Stratos Contributors. Modified: bounded scalar AAC spectral decoding, AUD-02a.
// Derived from: jellyfin-ffmpeg/libavcodec/aac/aacdec_proc_template.c @ 7250de8375a4
// Derived from: jellyfin-ffmpeg/libavcodec/aac/aacdec_tab.c @ 7250de8375a4

use crate::aac_enc::tables::{CODEBOOK_VECTORS, SCALEFACTOR_BITS, SCALEFACTOR_CODE, SPECTRAL_BITS, SPECTRAL_CODES};
use crate::ac3::bits::BitReader;
use std::sync::OnceLock;

const MAX_HUFFMAN_BITS: u32 = 19;
const MAX_ESCAPE_PREFIX: u32 = 8;

#[derive(Default)]
struct Node {
    next: [Option<usize>; 2],
    value: Option<usize>,
}

struct Tree(Vec<Node>);

impl Tree {
    fn new<T: Into<u32> + Copy>(codes: &[T], lengths: &[u8]) -> Option<Self> {
        let mut nodes = vec![Node::default()];
        for (symbol, (&code, &length)) in codes.iter().zip(lengths).enumerate() {
            let code = code.into();
            let mut cursor = 0;
            for shift in (0..length).rev() {
                let branch = ((code >> shift) & 1) as usize;
                if let Some(next) = nodes.get(cursor)?.next.get(branch).copied().flatten() {
                    cursor = next;
                } else {
                    let next = nodes.len();
                    *nodes.get_mut(cursor)?.next.get_mut(branch)? = Some(next);
                    nodes.push(Node::default());
                    cursor = next;
                }
            }
            nodes.get_mut(cursor)?.value = Some(symbol);
        }
        Some(Self(nodes))
    }

    fn read(&self, bits: &mut BitReader<'_>) -> Option<usize> {
        let mut node = self.0.first()?;
        for _ in 0..MAX_HUFFMAN_BITS {
            let branch = usize::from(bits.flag().ok()?);
            let next = node.next.get(branch).copied().flatten()?;
            node = self.0.get(next)?;
            if node.value.is_some() {
                return node.value;
            }
        }
        None
    }
}

struct Codebooks {
    scalefactor: Tree,
    spectral: Vec<Tree>,
}

fn codebooks() -> Option<&'static Codebooks> {
    static BOOKS: OnceLock<Option<Codebooks>> = OnceLock::new();
    BOOKS
        .get_or_init(|| {
            Some(Codebooks {
                scalefactor: Tree::new(&SCALEFACTOR_CODE, &SCALEFACTOR_BITS)?,
                spectral: SPECTRAL_CODES
                    .iter()
                    .zip(SPECTRAL_BITS)
                    .map(|(codes, lengths)| Tree::new(codes, lengths))
                    .collect::<Option<_>>()?,
            })
        })
        .as_ref()
}

pub(super) fn scale_delta(bits: &mut BitReader<'_>) -> Option<i32> {
    Some(i32::try_from(codebooks()?.scalefactor.read(bits)?).ok()? - 60)
}

fn escape(bits: &mut BitReader<'_>) -> Option<f32> {
    let mut width = 4;
    while bits.flag().ok()? {
        width += 1;
        if width > 4 + MAX_ESCAPE_PREFIX {
            return None;
        }
    }
    let magnitude = f64::from((1 << width) + bits.get(width).ok()?);
    Some((magnitude.cbrt() * magnitude) as f32)
}

pub(super) fn spectral_band(bits: &mut BitReader<'_>, book: u8, scale: f32, dst: &mut [f32]) -> Option<()> {
    let table = usize::from(book.checked_sub(1)?);
    let vectors = *CODEBOOK_VECTORS.get(table)?;
    let codebook = codebooks()?.spectral.get(table)?;
    let width = if book <= 4 { 4 } else { 2 };
    let unsigned = matches!(book, 3 | 4 | 7..=11);
    if dst.len() % width != 0 {
        return None;
    }
    for tuple in dst.chunks_exact_mut(width) {
        let symbol = codebook.read(bits)?;
        let start = symbol * width;
        let values = vectors.get(start..start + width)?;
        let mut negatives = [false; 4];
        if unsigned {
            for (&value, sign) in values.iter().zip(&mut negatives) {
                if value != 0.0 {
                    *sign = bits.flag().ok()?;
                }
            }
        }
        for (index, ((output, &value), negative)) in tuple.iter_mut().zip(values).zip(negatives).enumerate() {
            let escaped = book == 11
                && if index == 0 {
                    symbol / 17 == 16
                } else {
                    symbol % 17 == 16
                };
            let value = if escaped { escape(bits)? } else { value };
            *output = if negative { -value } else { value } * scale;
        }
    }
    Some(())
}

pub(super) fn noise_band(dst: &mut [f32], scale: f32, random: &mut u32) -> Option<()> {
    let mut energy = 0.0f32;
    for coefficient in dst.iter_mut() {
        *random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        *coefficient = (*random as i32) as f32;
        energy += *coefficient * *coefficient;
    }
    if energy == 0.0 || !energy.is_finite() {
        return None;
    }
    let gain = scale / energy.sqrt();
    for value in dst {
        *value *= gain;
    }
    Some(())
}
