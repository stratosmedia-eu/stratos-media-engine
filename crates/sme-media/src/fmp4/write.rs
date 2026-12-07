// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Box building blocks shared by the init and fragment writers: a buffer that writes a box header with a size patched
//! when the box ends, and the `ftyp`/`styp` boxes.

use std::fmt;

/// Why a box could not be written: the caller's values do not fit the format. A fixed reason, no data echoed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WriteError {
    /// Short fixed text naming the rule that was broken.
    pub reason: &'static str,
}

impl WriteError {
    pub(crate) const fn new(reason: &'static str) -> Self {
        Self { reason }
    }
}

impl fmt::Display for WriteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "cannot write box: {}", self.reason)
    }
}

impl std::error::Error for WriteError {}

/// The result type of the writers.
pub type Result<T> = std::result::Result<T, WriteError>;

/// An output buffer with box nesting: `begin` writes a placeholder size and the four-character code, `end` patches the
/// size. Nesting is tracked by the caller's use of `begin`/`end` pairs (no recursion over data).
pub(crate) struct BoxBuf {
    out: Vec<u8>,
    open: Vec<usize>,
}

impl BoxBuf {
    pub(crate) fn new() -> Self {
        Self {
            out: Vec::new(),
            open: Vec::new(),
        }
    }

    /// Opens a box with a 32-bit size.
    pub(crate) fn begin(&mut self, fourcc: &[u8; 4]) {
        self.open.push(self.out.len());
        self.out.extend_from_slice(&[0; 4]);
        self.out.extend_from_slice(fourcc);
    }

    /// Opens a full box (version and 24-bit flags follow the header).
    pub(crate) fn begin_full(&mut self, fourcc: &[u8; 4], version: u8, flags: u32) {
        self.begin(fourcc);
        self.out.push(version);
        self.out.extend_from_slice(&flags.to_be_bytes()[1..]);
    }

    /// Closes the innermost open box and writes its size.
    pub(crate) fn end(&mut self) -> Result<()> {
        let start = self
            .open
            .pop()
            .ok_or(WriteError::new("box closed that was not opened"))?;
        let size = u32::try_from(self.out.len() - start).map_err(|_| WriteError::new("box larger than 4 GiB"))?;
        self.out
            .get_mut(start..start + 4)
            .ok_or(WriteError::new("box closed before its header was written"))?
            .copy_from_slice(&size.to_be_bytes());
        Ok(())
    }

    pub(crate) fn u16(&mut self, value: u16) {
        self.out.extend_from_slice(&value.to_be_bytes());
    }

    pub(crate) fn u32(&mut self, value: u32) {
        self.out.extend_from_slice(&value.to_be_bytes());
    }

    pub(crate) fn u64(&mut self, value: u64) {
        self.out.extend_from_slice(&value.to_be_bytes());
    }

    pub(crate) fn bytes(&mut self, data: &[u8]) {
        self.out.extend_from_slice(data);
    }

    pub(crate) fn zeros(&mut self, count: usize) {
        self.out.resize(self.out.len() + count, 0);
    }

    /// Current length, for offsets that are patched later.
    pub(crate) fn len(&self) -> usize {
        self.out.len()
    }

    /// Overwrites four bytes at `at` (a data offset known only after the enclosing box ended).
    pub(crate) fn patch_u32(&mut self, at: usize, value: u32) -> Result<()> {
        let slot = self
            .out
            .get_mut(at..at + 4)
            .ok_or(WriteError::new("patch position outside the buffer"))?;
        slot.copy_from_slice(&value.to_be_bytes());
        Ok(())
    }

    /// The finished bytes; every box must be closed.
    pub(crate) fn finish(self) -> Result<Vec<u8>> {
        if self.open.is_empty() {
            Ok(self.out)
        } else {
            Err(WriteError::new("box left open"))
        }
    }
}

fn type_box(fourcc: &[u8; 4], major_brand: [u8; 4], minor_version: u32, compatible: &[[u8; 4]]) -> Result<Vec<u8>> {
    let mut buf = BoxBuf::new();
    buf.begin(fourcc);
    buf.bytes(&major_brand);
    buf.u32(minor_version);
    for brand in compatible {
        buf.bytes(brand);
    }
    buf.end()?;
    buf.finish()
}

/// The `ftyp` box that starts an initialisation segment.
pub fn write_ftyp(major_brand: [u8; 4], minor_version: u32, compatible: &[[u8; 4]]) -> Result<Vec<u8>> {
    type_box(b"ftyp", major_brand, minor_version, compatible)
}

/// The `styp` box that starts a media segment (same layout as `ftyp`).
pub fn write_styp(major_brand: [u8; 4], minor_version: u32, compatible: &[[u8; 4]]) -> Result<Vec<u8>> {
    type_box(b"styp", major_brand, minor_version, compatible)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ftyp_and_styp_layout() {
        let ftyp = write_ftyp(*b"isom", 512, &[*b"isom", *b"iso6", *b"cmfc"]).expect("fits");
        assert_eq!(&ftyp[..8], &[0, 0, 0, 28, b'f', b't', b'y', b'p']);
        assert_eq!(&ftyp[8..16], b"isom\0\0\x02\0");
        assert_eq!(ftyp.len(), 28);
        let styp = write_styp(*b"msdh", 0, &[*b"msdh", *b"msix"]).expect("fits");
        assert_eq!((styp.len(), &styp[4..8]), (24, &b"styp"[..]));
    }

    #[test]
    fn box_buf_patches_nested_sizes_and_refuses_unbalanced_use() {
        let mut buf = BoxBuf::new();
        buf.begin(b"moov");
        buf.begin_full(b"mvhd", 1, 0x000203);
        buf.u32(7);
        buf.end().expect("inner");
        buf.end().expect("outer");
        let data = buf.finish().expect("closed");
        assert_eq!(
            data,
            [
                0, 0, 0, 24, b'm', b'o', b'o', b'v', 0, 0, 0, 16, b'm', b'v', b'h', b'd', 1, 0, 2, 3, 0, 0, 0, 7
            ]
        );
        let mut open = BoxBuf::new();
        open.begin(b"free");
        assert!(open.finish().is_err());
        assert!(BoxBuf::new().end().is_err());
    }
}
