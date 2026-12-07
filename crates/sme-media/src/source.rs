// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Byte sources: read-only, bounds-checked access to the bytes of one media file, over an in-memory slice or any
//! `Read + Seek`. Every read is checked against the length with checked arithmetic; a short or out-of-range read is
//! `Malformed`, never a panic, and nothing is allocated before the size is checked.

use crate::limits::{MAX_CONTAINER_DEPTH, MAX_INDEX_ENTRIES, MAX_METADATA_BOX_SIZE};
use crate::malformed::{Error, Malformed, Result};
use std::io::{ErrorKind, Read, Seek, SeekFrom};

/// Seekable, read-only access to the bytes of one file.
pub trait ByteSource {
    /// Total length in bytes.
    fn len(&self) -> u64;

    /// True for an empty file.
    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Fills `buf` with the bytes at `offset`.
    ///
    /// A range that is not inside the file, or a reader that ends earlier than its length said, is `Malformed`.
    fn read_exact_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<()>;
}

/// Checks that `length` bytes at `offset` lie inside a file of `total` bytes (overflow-safe).
pub fn check_range(total: u64, offset: u64, length: u64) -> std::result::Result<(), Malformed> {
    match offset.checked_add(length) {
        Some(end) if end <= total => Ok(()),
        _ => Err(Malformed::new(
            offset.min(total),
            "range extends past the end of the file",
        )),
    }
}

/// Checks that a box or element about to be loaded whole is within `MAX_METADATA_BOX_SIZE` and the file.
pub fn check_loadable(total: u64, offset: u64, size: u64) -> std::result::Result<(), Malformed> {
    if size > MAX_METADATA_BOX_SIZE {
        return Err(Malformed::new(offset, "metadata box larger than the limit"));
    }
    check_range(total, offset, size)
}

/// Checks a table of `count` entries of `entry_size` bytes (greater than zero): the count within `MAX_INDEX_ENTRIES`
/// and the table inside the file, with checked multiplication.
pub fn check_table(total: u64, offset: u64, count: u64, entry_size: u64) -> std::result::Result<(), Malformed> {
    if entry_size == 0 || count > MAX_INDEX_ENTRIES {
        return Err(Malformed::new(offset, "entry count above the limit"));
    }
    let bytes = count
        .checked_mul(entry_size)
        .ok_or(Malformed::new(offset, "table size overflows"))?;
    check_range(total, offset, bytes)
}

/// Checks a nesting depth (the top level is 1) against `MAX_CONTAINER_DEPTH`.
pub fn check_depth(offset: u64, depth: usize) -> std::result::Result<(), Malformed> {
    if depth > MAX_CONTAINER_DEPTH {
        return Err(Malformed::new(offset, "nesting deeper than the limit"));
    }
    Ok(())
}

/// Reads a box or element payload whole, after `check_loadable` (the allocation is at most the limit).
pub fn read_loadable(source: &mut dyn ByteSource, offset: u64, size: u64) -> Result<Vec<u8>> {
    check_loadable(source.len(), offset, size)?;
    let size = usize::try_from(size).map_err(|_| Malformed::new(offset, "size does not fit memory"))?;
    let mut data = vec![0; size];
    source.read_exact_at(offset, &mut data)?;
    Ok(data)
}

/// A source over bytes in memory.
#[derive(Debug, Clone, Copy)]
pub struct SliceSource<'a> {
    data: &'a [u8],
}

impl<'a> SliceSource<'a> {
    /// Creates a source over `data`.
    pub fn new(data: &'a [u8]) -> Self {
        Self { data }
    }
}

impl ByteSource for SliceSource<'_> {
    fn len(&self) -> u64 {
        self.data.len() as u64
    }

    fn read_exact_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<()> {
        check_range(self.len(), offset, buf.len() as u64)?;
        let start = usize::try_from(offset).map_err(|_| Malformed::new(offset, "offset does not fit memory"))?;
        let bytes = self
            .data
            .get(start..)
            .and_then(|rest| rest.get(..buf.len()))
            .ok_or(Malformed::new(offset, "range extends past the end of the file"))?;
        buf.copy_from_slice(bytes);
        Ok(())
    }
}

/// A source over any `Read + Seek` (a file); its length is read once when it is created.
#[derive(Debug)]
pub struct ReaderSource<R: Read + Seek> {
    reader: R,
    len: u64,
}

impl<R: Read + Seek> ReaderSource<R> {
    /// Creates a source; seeks to the end to learn the length.
    pub fn new(mut reader: R) -> std::io::Result<Self> {
        let len = reader.seek(SeekFrom::End(0))?;
        Ok(Self { reader, len })
    }

    /// Gives the reader back.
    pub fn into_inner(self) -> R {
        self.reader
    }
}

impl<R: Read + Seek> ByteSource for ReaderSource<R> {
    fn len(&self) -> u64 {
        self.len
    }

    fn read_exact_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<()> {
        check_range(self.len, offset, buf.len() as u64)?;
        self.reader.seek(SeekFrom::Start(offset))?;
        let mut done = 0;
        while let Some(rest) = buf.get_mut(done..).filter(|rest| !rest.is_empty()) {
            let room = rest.len();
            match self.reader.read(rest) {
                Ok(0) => {
                    return Err(Error::Malformed(Malformed::new(
                        offset + done as u64,
                        "file ended earlier than its length said",
                    )));
                }
                // A reader may not report more than it was given (`Read`'s contract); clamp so `done` stays in range.
                Ok(n) => done += n.min(room),
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) => return Err(e.into()),
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A reader that claims to have read more than it was given (breaking `Read`'s contract).
    struct Boasting;

    impl Read for Boasting {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            buf.fill(1);
            Ok(buf.len() + 100)
        }
    }

    impl Seek for Boasting {
        fn seek(&mut self, _: SeekFrom) -> std::io::Result<u64> {
            Ok(64)
        }
    }

    #[test]
    fn reader_source_reader_reporting_too_much_fills_the_buffer_without_panicking() {
        let mut source = ReaderSource::new(Boasting).expect("length");
        let mut buf = [0u8; 16];
        assert!(source.read_exact_at(0, &mut buf).is_ok());
        assert_eq!(buf, [1u8; 16]);
    }
    use std::io::Cursor;

    const DATA: [u8; 8] = [1, 2, 3, 4, 5, 6, 7, 8];

    fn sources() -> Vec<Box<dyn ByteSource>> {
        vec![
            Box::new(SliceSource::new(&DATA)),
            Box::new(ReaderSource::new(Cursor::new(DATA.to_vec())).expect("cursor")),
        ]
    }

    fn malformed(result: Result<()>) -> Malformed {
        match result {
            Err(Error::Malformed(m)) => m,
            other => panic!("expected Malformed, got {other:?}"),
        }
    }

    #[test]
    fn read_exact_at_range_inside_fills_the_buffer() {
        for mut source in sources() {
            let mut buf = [0; 3];
            source.read_exact_at(2, &mut buf).expect("inside");
            assert_eq!(buf, [3, 4, 5]);
            assert_eq!(source.len(), 8);
            assert!(!source.is_empty());
        }
    }

    #[test]
    fn read_exact_at_truncated_input_is_malformed_at_the_offset() {
        for mut source in sources() {
            let m = malformed(source.read_exact_at(6, &mut [0; 4]));
            assert_eq!(m.offset, 6);
            assert!(m.reason.contains("past the end"));
        }
    }

    #[test]
    fn read_exact_at_offset_beyond_the_end_or_overflowing_is_malformed() {
        for mut source in sources() {
            assert_eq!(malformed(source.read_exact_at(9, &mut [0; 1])).offset, 8);
            malformed(source.read_exact_at(u64::MAX, &mut [0; 1]));
            malformed(source.read_exact_at(u64::MAX - 1, &mut [0; 8]));
        }
    }

    #[test]
    fn read_exact_at_zero_length_at_the_end_is_fine() {
        for mut source in sources() {
            source.read_exact_at(8, &mut []).expect("empty read at the end");
            malformed(source.read_exact_at(9, &mut []));
        }
    }

    /// Claims 8 bytes but yields 5: a file truncated while it is read.
    struct Shrinking(Cursor<Vec<u8>>);

    impl Read for Shrinking {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.0.read(buf)
        }
    }

    impl Seek for Shrinking {
        fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
            match pos {
                SeekFrom::End(0) => Ok(8),
                other => self.0.seek(other),
            }
        }
    }

    #[test]
    fn reader_source_shorter_than_its_length_is_malformed_not_a_loop() {
        let mut source = ReaderSource::new(Shrinking(Cursor::new(vec![1, 2, 3, 4, 5]))).expect("source");
        let m = malformed(source.read_exact_at(0, &mut [0; 8]));
        assert_eq!(m.offset, 5);
        assert!(m.reason.contains("ended earlier"));
    }

    struct Failing;

    impl Read for Failing {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::Error::new(ErrorKind::PermissionDenied, "no"))
        }
    }

    impl Seek for Failing {
        fn seek(&mut self, _: SeekFrom) -> std::io::Result<u64> {
            Ok(4)
        }
    }

    #[test]
    fn reader_source_io_failure_is_not_reported_as_malformed() {
        let mut source = ReaderSource::new(Failing).expect("source");
        assert!(matches!(source.read_exact_at(0, &mut [0; 2]), Err(Error::Io(_))));
    }

    #[test]
    fn check_range_boundaries() {
        assert!(check_range(8, 0, 8).is_ok());
        assert!(check_range(8, 8, 0).is_ok());
        assert!(check_range(8, 4, 5).is_err());
        assert!(check_range(8, 4, u64::MAX).is_err());
        assert!(check_range(8, u64::MAX, 1).is_err());
    }

    #[test]
    fn check_loadable_refuses_a_box_above_the_limit_before_any_read() {
        let m = check_loadable(u64::MAX, 0, MAX_METADATA_BOX_SIZE + 1).expect_err("above the limit");
        assert!(m.reason.contains("limit"));
        assert!(check_loadable(100, 0, 100).is_ok());
        assert!(check_loadable(100, 0, 101).is_err());
    }

    #[test]
    fn check_table_count_times_entry_size_beyond_the_file_is_malformed() {
        // PROBE-02-malformed M10: stsz with 100,000,000 samples in a small file.
        assert!(check_table(277_000, 0, 100_000_000, 4).is_err());
        assert!(check_table(277_000, 0, MAX_INDEX_ENTRIES, 1).is_err());
        assert!(check_table(277_000, 0, 1000, 4).is_ok());
        assert!(check_table(277_000, 0, 10, 0).is_err());
        assert!(check_table(u64::MAX, 0, MAX_INDEX_ENTRIES, u64::MAX).is_err());
    }

    #[test]
    fn check_depth_rejects_only_beyond_the_limit() {
        assert!(check_depth(0, 1).is_ok());
        assert!(check_depth(0, MAX_CONTAINER_DEPTH).is_ok());
        assert!(check_depth(0, MAX_CONTAINER_DEPTH + 1).is_err());
        assert!(check_depth(0, 150).is_err());
    }

    #[test]
    fn read_loadable_reads_inside_and_refuses_outside() {
        let mut source = SliceSource::new(&DATA);
        assert_eq!(read_loadable(&mut source, 1, 3).expect("inside"), vec![2, 3, 4]);
        assert!(read_loadable(&mut source, 6, 4).is_err());
        assert!(read_loadable(&mut source, 0, MAX_METADATA_BOX_SIZE + 1).is_err());
    }
}
