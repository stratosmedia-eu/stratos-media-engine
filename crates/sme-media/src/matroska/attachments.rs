// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2003-2008 The FFmpeg Project
// Copyright (c) Stratos Contributors. Modified: classify Matroska picture attachments, 2026-12-06.
// Derived from: jellyfin-ffmpeg/libavformat/matroskadec.c @ 7250de8375a4

//! The `Attachments` element (RFC 9559 section 5.1.6): the files a Matroska file carries (fonts for ASS subtitles,
//! cover art). FFmpeg turns each into a stream after the tracks (`matroska_read_header`, matroskadec.c). This scan
//! retains the file name, MIME type and data range for both attached pictures and opaque attachment streams.

use super::ebml::{ElementHeader, children, parse_uint, read_payload};
use crate::codec::CodecId;
use crate::malformed::Result;
use crate::source::ByteSource;
use crate::tag_list::{MAX_TAG_VALUE, c_string};

/// `AttachedFile`.
const ATTACHED_FILE: u32 = 0x61A7;
/// `FileDescription`.
const FILE_DESCRIPTION: u32 = 0x467E;
/// `FileName`.
const FILE_NAME: u32 = 0x466E;
/// `FileMediaType` (FFmpeg: `FILEMIMETYPE`).
const FILE_MIME_TYPE: u32 = 0x4660;
/// `FileData`.
const FILE_DATA: u32 = 0x465C;
/// `FileUID`.
const FILE_UID: u32 = 0x46AE;

/// The most attachments read from a file (a hostile file may list millions; real files have a few fonts, up to a few
/// hundred for a release with every font of a typeset ASS track).
pub const MAX_ATTACHMENTS: usize = 1024;

/// Maximum size of a single extracted attachment (32 MiB): real embedded fonts (including large CJK TTC/OTF families)
/// are typically tens of KiB up to ~25 MiB; larger attachments fall back to FFmpeg so hostile or unexpected huge blobs
/// are not written unconditionally (SUB-05, security.md).
pub const MAX_ATTACHMENT_BYTES: u64 = 32 * 1024 * 1024;

/// Chunk size used when streaming attachment bytes from a [`ByteSource`] to an output writer (64 KiB).
const COPY_CHUNK_BYTES: usize = 64 * 1024;

/// MIME type prefixes and the codec FFmpeg names for them (`mkv_mime_tags`, matroskadec.c:825); other types have none.
const MIME_CODECS: [(&str, CodecId); 4] = [
    ("application/x-truetype-font", CodecId::Ttf),
    ("application/x-font", CodecId::Ttf),
    ("application/vnd.ms-opentype", CodecId::Otf),
    ("binary", CodecId::BinData),
];

/// Image MIME types recognized for native probing (`mkv_image_mime_tags`, matroskadec.c:816).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PictureKind {
    Jpeg,
    Png,
    Unsupported,
}

/// One attached file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attachment {
    /// `FileUID`, the number tags refer to the file by (0 when the file gives none).
    pub uid: u64,
    /// The file name (the `filename` tag).
    pub filename: String,
    /// The MIME type (the `mimetype` tag).
    pub mime: String,
    /// `FileDescription` (the `title` tag).
    pub description: Option<String>,
    /// Byte offset of `FileData` payload in the Matroska file.
    pub data_offset: u64,
    /// The length of the file data: ffprobe's `extradata_size`.
    pub size: u64,
}

impl Attachment {
    pub(super) fn picture_kind(&self) -> Option<PictureKind> {
        if self.mime.starts_with("image/jpeg") {
            Some(PictureKind::Jpeg)
        } else if self.mime.starts_with("image/png") {
            Some(PictureKind::Png)
        } else {
            (self.mime.starts_with("image/gif") || self.mime.starts_with("image/tiff"))
                .then_some(PictureKind::Unsupported)
        }
    }

    /// The codec FFmpeg gives the stream: named from the MIME type, [`None`] when it names none (ffprobe then prints no
    /// `codec_name`).
    pub fn codec(&self) -> Option<CodecId> {
        MIME_CODECS
            .iter()
            .find(|(prefix, _)| self.mime.starts_with(prefix))
            .map(|(_, codec)| codec.clone())
    }
}

/// The attachments read from the `Attachments` elements of a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadAttachments {
    /// The files, in file order.
    pub files: Vec<Attachment>,
    /// `true` when the entire file list is suitable for the native `-dump_attachment` path.
    pub complete: bool,
    /// Whether all entries were read, including the ones that `ffprobe` presents as video streams.
    pub(super) probe_complete: bool,
}

impl Default for ReadAttachments {
    fn default() -> Self {
        Self {
            files: Vec::new(),
            complete: true,
            probe_complete: true,
        }
    }
}

/// Reads one `Attachments` element into `out`.
///
/// # Errors
///
/// [`crate::malformed::Error::Malformed`] for a broken element.
pub fn read_attachments(source: &mut dyn ByteSource, header: &ElementHeader, out: &mut ReadAttachments) -> Result<()> {
    for entry in children(source, header)? {
        if entry.id != ATTACHED_FILE {
            continue;
        }
        if out.files.len() >= MAX_ATTACHMENTS {
            out.complete = false;
            out.probe_complete = false;
            return Ok(());
        }
        match read_attached_file(source, &entry)? {
            Some(file) => {
                out.complete &= file.picture_kind().is_none();
                out.files.push(file);
            }
            None => {
                out.complete = false;
                out.probe_complete = false;
            }
        }
    }
    Ok(())
}

/// Copies `attachment`'s `FileData` bytes from `source` into `writer` in fixed-size chunks without loading the whole
/// file or attachment into memory.
///
/// Returns `Ok(false)` without writing when `attachment.size` exceeds [`MAX_ATTACHMENT_BYTES`] or the byte range lies
/// outside `source`; returns `Ok(true)` once all bytes are written.
///
/// # Errors
///
/// Propagates I/O errors from `writer`.
pub fn copy_attachment_data(
    source: &mut dyn ByteSource,
    attachment: &Attachment,
    writer: &mut dyn std::io::Write,
) -> std::io::Result<bool> {
    if attachment.size > MAX_ATTACHMENT_BYTES {
        return Ok(false);
    }
    let Some(end) = attachment.data_offset.checked_add(attachment.size) else {
        return Ok(false);
    };
    if end > source.len() {
        return Ok(false);
    }
    let mut buf = [0u8; COPY_CHUNK_BYTES];
    let mut offset = attachment.data_offset;
    let mut remaining = attachment.size;
    while remaining > 0 {
        let take = usize::try_from(remaining.min(COPY_CHUNK_BYTES as u64)).unwrap_or(COPY_CHUNK_BYTES);
        let Some(chunk) = buf.get_mut(..take) else {
            return Ok(false);
        };
        if source.read_exact_at(offset, chunk).is_err() {
            return Ok(false);
        }
        writer.write_all(chunk)?;
        let Some(next) = offset.checked_add(take as u64) else {
            return Ok(false);
        };
        offset = next;
        remaining -= take as u64;
    }
    Ok(true)
}

/// One `AttachedFile`; `None` for an entry FFmpeg drops ("incomplete attachment": no name, MIME type or data), one that
/// repeats an element, or one containing a string the probe does not read.
fn read_attached_file(source: &mut dyn ByteSource, entry: &ElementHeader) -> Result<Option<Attachment>> {
    let (mut filename, mut mime, mut description) = (None, None, None);
    let (mut uid, mut data_range) = (None, None);
    for child in children(source, entry)? {
        let slot = match child.id {
            FILE_NAME => &mut filename,
            FILE_MIME_TYPE => &mut mime,
            FILE_DESCRIPTION => &mut description,
            FILE_UID => {
                if uid.is_some() {
                    return Ok(None);
                }
                uid = Some(parse_uint(&read_payload(source, &child)?, child.offset)?);
                continue;
            }
            FILE_DATA => {
                if data_range.is_some() || child.unknown_size {
                    return Ok(None);
                }
                let data_offset = child.data_offset();
                let Some(end) = data_offset.checked_add(child.data_size) else {
                    return Ok(None);
                };
                if end > source.len() {
                    return Ok(None);
                }
                data_range = Some((data_offset, child.data_size));
                continue;
            }
            _ => continue,
        };
        if slot.is_some() || child.data_size > MAX_TAG_VALUE as u64 {
            return Ok(None);
        }
        let Some(text) = c_string(&read_payload(source, &child)?) else {
            return Ok(None);
        };
        *slot = Some(text);
    }
    let (Some(filename), Some(mime), Some((data_offset, size))) = (filename, mime, data_range) else {
        return Ok(None);
    };
    if size == 0 {
        return Ok(None);
    }
    Ok(Some(Attachment {
        uid: uid.unwrap_or(0),
        filename,
        mime,
        description,
        data_offset,
        size,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::SliceSource;

    /// An element with a one-byte size field (payloads under 128 bytes).
    fn el(id: &[u8], payload: &[u8]) -> Vec<u8> {
        let mut out = id.to_vec();
        out.push(0x80 | payload.len() as u8);
        out.extend_from_slice(payload);
        out
    }

    fn file(name: &str, mime: &str, data: &[u8]) -> Vec<u8> {
        let mut inner = el(&[0x46, 0x6E], name.as_bytes());
        inner.extend(el(&[0x46, 0x60], mime.as_bytes()));
        inner.extend(el(&[0x46, 0x5C], data));
        el(&[0x61, 0xA7], &inner)
    }

    fn read_with_bytes(files: &[Vec<u8>]) -> (Vec<u8>, ReadAttachments) {
        let body: Vec<u8> = files.concat();
        let mut bytes = vec![0x19, 0x41, 0xA4, 0x69, 0x80 | body.len() as u8];
        bytes.extend(body);
        let mut source = SliceSource::new(&bytes);
        let header = super::super::ebml::read_header(&mut source, 0, bytes.len() as u64).expect("header");
        let mut out = ReadAttachments::default();
        read_attachments(&mut source, &header, &mut out).expect("reads");
        (bytes, out)
    }

    fn read(files: &[Vec<u8>]) -> ReadAttachments {
        read_with_bytes(files).1
    }

    #[test]
    fn read_attachments_font_gives_name_mime_offset_and_size() {
        let (bytes, out) = read_with_bytes(&[file("a.ttf", "application/x-truetype-font", b"12345")]);
        assert!(out.complete);
        assert_eq!(out.files.len(), 1);
        assert_eq!(out.files[0].filename, "a.ttf");
        assert_eq!(out.files[0].size, 5);
        assert_eq!(out.files[0].codec(), Some(CodecId::Ttf));
        let mut copied = Vec::new();
        let ok = copy_attachment_data(&mut SliceSource::new(&bytes), &out.files[0], &mut copied).expect("copy");
        assert!(ok);
        assert_eq!(copied, b"12345");
    }

    #[test]
    fn read_attachments_unknown_mime_has_no_codec() {
        let out = read(&[file("a.ttf", "font/ttf", b"12345")]);
        assert!(out.complete);
        assert_eq!(out.files[0].codec(), None);
    }

    #[test]
    fn read_attachments_retains_pictures_in_order_for_probing_only() {
        let out = read(&[file("a.png", "image/png", b"12345"), file("a.ttf", "font/ttf", b"font")]);
        assert!(!out.complete);
        assert!(out.probe_complete);
        assert_eq!(out.files[0].picture_kind(), Some(PictureKind::Png));
        assert_eq!(out.files[1].picture_kind(), None);
    }

    #[test]
    fn read_attachments_empty_data_and_missing_mime_are_incomplete() {
        let out = read(&[file("a.ttf", "font/ttf", b"")]);
        assert!(!out.complete);
        assert!(!out.probe_complete);
        let no_mime = el(&[0x61, 0xA7], &el(&[0x46, 0x6E], b"x"));
        assert!(!read(&[no_mime]).complete);
    }

    #[test]
    fn copy_attachment_data_enforces_size_limit_and_bounds() {
        let data = b"abcdef";
        let mut src = SliceSource::new(data);
        let over_limit = Attachment {
            uid: 0,
            filename: "big.ttf".into(),
            mime: "application/x-truetype-font".into(),
            description: None,
            data_offset: 0,
            size: MAX_ATTACHMENT_BYTES + 1,
        };
        let mut out = Vec::new();
        assert!(!copy_attachment_data(&mut src, &over_limit, &mut out).expect("no io err"));
        assert!(out.is_empty());

        let out_of_bounds = Attachment {
            data_offset: 4,
            size: 4,
            ..over_limit
        };
        assert!(!copy_attachment_data(&mut src, &out_of_bounds, &mut out).expect("no io err"));
        assert!(out.is_empty());
    }
}
