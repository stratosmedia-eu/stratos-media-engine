// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The result of reading a hostile file: a malformed file is a normal outcome with an offset and a short fixed reason
//! (security.md), never a panic and never an echo of file content. A real I/O failure of the underlying reader and a
//! container SME cannot probe yet are kept apart.

use std::fmt;

/// A malformed media file: where the problem was found and why.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Malformed {
    /// Byte offset in the input.
    pub offset: u64,
    /// Short fixed text naming the broken rule.
    pub reason: &'static str,
}

impl Malformed {
    /// Creates the value.
    pub const fn new(offset: u64, reason: &'static str) -> Self {
        Self { offset, reason }
    }
}

impl fmt::Display for Malformed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "malformed at offset {}: {}", self.offset, self.reason)
    }
}

impl std::error::Error for Malformed {}

/// Why a read did not give bytes.
#[derive(Debug)]
pub enum Error {
    /// The file is malformed (truncated, a size or count out of range, a limit exceeded).
    Malformed(Malformed),
    /// The file may be fine, but SME cannot read it (yet): an unknown or not yet implemented container or feature.
    Unsupported(&'static str),
    /// The reader failed for a reason that is not about the file's content (a disk or permission error, a
    /// cancelled caller stream).
    Io(std::io::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Malformed(m) => m.fmt(f),
            Self::Unsupported(what) => write!(f, "unsupported: {what}"),
            Self::Io(e) => write!(f, "i/o error: {}", e.kind()),
        }
    }
}

impl std::error::Error for Error {}

impl From<Malformed> for Error {
    fn from(value: Malformed) -> Self {
        Self::Malformed(value)
    }
}

impl From<std::io::Error> for Error {
    fn from(value: std::io::Error) -> Self {
        Self::Io(value)
    }
}

/// The result type of the readers.
pub type Result<T> = std::result::Result<T, Error>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_names_offset_and_reason_only() {
        assert_eq!(
            Malformed::new(28, "box extends past the end").to_string(),
            "malformed at offset 28: box extends past the end"
        );
    }

    #[test]
    fn io_error_display_hides_the_message() {
        let error = Error::Io(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "/secret/path",
        ));
        assert_eq!(error.to_string(), "i/o error: permission denied");
    }
}
