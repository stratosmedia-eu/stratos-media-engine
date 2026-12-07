// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2003-2004 Ronald Bultje <rbultje@ronald.bitfreak.net>
// Copyright (c) 2010  Aurelien Jacobs <aurel@gnuage.org>
// Copyright (c) 2003-2008 The FFmpeg Project
// Copyright (c) Stratos Contributors. Modified: ported to Rust (the rules of `matroska_convert_tag` and
// `matroska_convert_tags` with an explicit stack and bounded depth), 2026-10-23.
// Derived from: ffmpeg/libavformat/matroskadec.c @ 1041abdc962f

//! The tags ffprobe prints for a Matroska or WebM file: the `Tags` elements and how FFmpeg's demuxer turns their
//! `SimpleTag`s into dictionary entries, for the file and for the tracks a `Targets` element names.
//!
//! The conversion is FFmpeg's, not the specification's: a `SimpleTag` with a language other than `und` is stored under
//! `NAME-lang` (and under `NAME` only when `TagDefault` is set, which FFmpeg reads as 0 when the element is absent), nested
//! tags get the parent's key as a prefix, and a tag whose `Targets` has a `TargetType` prefixes its keys with it. Tags for
//! chapters and attachments are not read (neither is in the model yet). Nothing here panics on file content, and the
//! nesting of `SimpleTag`s is walked with an explicit stack.

use super::ebml::{ElementHeader, children, parse_uint, read_payload};
use crate::malformed::Result;
use crate::source::ByteSource;
use crate::tag_list::{MAX_TAG_VALUE, MAX_TAGS, TagList, c_string};

/// `Tags` (RFC 9559 section 5.1.8).
pub const TAGS: u32 = 0x1254C367;
const TAG: u32 = 0x7373;
const TARGETS: u32 = 0x63C0;
const TARGET_TYPE: u32 = 0x63CA;
const TAG_TRACK_UID: u32 = 0x63C5;
const TAG_CHAPTER_UID: u32 = 0x63C4;
const TAG_ATTACHMENT_UID: u32 = 0x63C6;
const SIMPLE_TAG: u32 = 0x67C8;
const TAG_NAME: u32 = 0x45A3;
const TAG_STRING: u32 = 0x4487;
const TAG_LANGUAGE: u32 = 0x447A;
const TAG_DEFAULT: u32 = 0x4484;
/// The `TagDefault` ID older muxers wrote by mistake, which FFmpeg also reads.
const TAG_DEFAULT_BUG: u32 = 0x44B4;

/// How deep `SimpleTag`s may nest. Real files nest one or two levels (a tag with its sub-tags); FFmpeg's own limit for
/// EBML nesting is 16.
const MAX_TAG_DEPTH: usize = 8;
/// The most `SimpleTag`s read from a file, nested ones included.
const MAX_SIMPLE_TAGS: usize = 4 * MAX_TAGS;
/// The most `Tag` elements read from a file.
const MAX_TAG_ELEMENTS: usize = 4 * MAX_TAGS;

/// One `SimpleTag` with the indexes of its nested ones.
struct SimpleTag {
    name: Option<String>,
    string: Option<String>,
    language: String,
    default: u64,
    children: Vec<usize>,
}

/// One `Tag` element: what it targets and its `SimpleTag` tree.
pub struct TagGroup {
    /// `TargetType`, the prefix of the keys of a file-level group.
    target_type: Option<String>,
    track_uid: u64,
    chapter_uid: u64,
    attachment_uid: u64,
    nodes: Vec<SimpleTag>,
    roots: Vec<usize>,
}

/// What reading the `Tags` elements gave.
pub struct ReadTags {
    /// The groups, in file order.
    pub groups: Vec<TagGroup>,
    /// `false` when a limit was hit or a string could not be read.
    pub complete: bool,
}

impl ReadTags {
    /// Whether a group aims at an attachment (`TagAttachmentUID`): FFmpeg adds its tags to that attachment stream, which
    /// [`apply`] does not.
    pub fn targets_attachments(&self) -> bool {
        self.groups.iter().any(|group| group.attachment_uid != 0)
    }
}

impl Default for ReadTags {
    fn default() -> Self {
        Self {
            groups: Vec::new(),
            complete: true,
        }
    }
}

/// Reads the `Tag` elements of one `Tags` element into `out`.
pub fn read_tags(source: &mut dyn ByteSource, header: &ElementHeader, out: &mut ReadTags) -> Result<()> {
    for tag in children(source, header)? {
        if tag.id != TAG {
            continue;
        }
        if out.groups.len() >= MAX_TAG_ELEMENTS {
            out.complete = false;
            return Ok(());
        }
        let group = read_group(source, &tag, &mut out.complete)?;
        out.groups.push(group);
    }
    Ok(())
}

fn text(source: &mut dyn ByteSource, header: &ElementHeader, complete: &mut bool) -> Result<Option<String>> {
    if header.data_size > MAX_TAG_VALUE as u64 {
        *complete = false;
        return Ok(None);
    }
    let text = c_string(&read_payload(source, header)?);
    if text.is_none() {
        *complete = false;
    }
    Ok(text)
}

fn read_group(source: &mut dyn ByteSource, tag: &ElementHeader, complete: &mut bool) -> Result<TagGroup> {
    let mut group = TagGroup {
        target_type: None,
        track_uid: 0,
        chapter_uid: 0,
        attachment_uid: 0,
        nodes: Vec::new(),
        roots: Vec::new(),
    };
    // (the SimpleTag element, its node, its depth)
    let mut stack: Vec<(ElementHeader, usize, usize)> = Vec::new();
    for child in children(source, tag)? {
        match child.id {
            TARGETS => {
                for target in children(source, &child)? {
                    let uid = |source: &mut dyn ByteSource| -> Result<u64> {
                        Ok(parse_uint(&read_payload(source, &target)?, target.offset)?)
                    };
                    match target.id {
                        TARGET_TYPE => group.target_type = text(source, &target, complete)?,
                        TAG_TRACK_UID => group.track_uid = uid(source)?,
                        TAG_CHAPTER_UID => group.chapter_uid = uid(source)?,
                        TAG_ATTACHMENT_UID => group.attachment_uid = uid(source)?,
                        _ => {}
                    }
                }
            }
            SIMPLE_TAG => {
                if group.nodes.len() >= MAX_SIMPLE_TAGS {
                    *complete = false;
                    continue;
                }
                group.roots.push(group.nodes.len());
                stack.push((child, group.nodes.len(), 1));
                group.nodes.push(new_node());
            }
            _ => {}
        }
        // Walk the SimpleTags found so far, children before the next sibling (order does not matter for the tree).
        while let Some((element, node, depth)) = stack.pop() {
            for part in children(source, &element)? {
                match part.id {
                    TAG_NAME => set_text(&mut group.nodes, node, Field::Name, source, &part, complete)?,
                    TAG_STRING => set_text(&mut group.nodes, node, Field::String, source, &part, complete)?,
                    TAG_LANGUAGE => set_text(&mut group.nodes, node, Field::Language, source, &part, complete)?,
                    TAG_DEFAULT | TAG_DEFAULT_BUG => {
                        let value = parse_uint(&read_payload(source, &part)?, part.offset)?;
                        if let Some(n) = group.nodes.get_mut(node) {
                            n.default = value;
                        }
                    }
                    SIMPLE_TAG => {
                        if depth >= MAX_TAG_DEPTH || group.nodes.len() >= MAX_SIMPLE_TAGS {
                            *complete = false;
                            continue;
                        }
                        let index = group.nodes.len();
                        group.nodes.push(new_node());
                        if let Some(n) = group.nodes.get_mut(node) {
                            n.children.push(index);
                        }
                        stack.push((part, index, depth + 1));
                    }
                    _ => {}
                }
            }
        }
    }
    Ok(group)
}

fn new_node() -> SimpleTag {
    SimpleTag {
        name: None,
        string: None,
        // FFmpeg's default for `TagLanguage` (the specification's too).
        language: "und".to_owned(),
        default: 0,
        children: Vec::new(),
    }
}

enum Field {
    Name,
    String,
    Language,
}

fn set_text(
    nodes: &mut [SimpleTag],
    node: usize,
    field: Field,
    source: &mut dyn ByteSource,
    part: &ElementHeader,
    complete: &mut bool,
) -> Result<()> {
    let value = text(source, part, complete)?;
    if let Some(n) = nodes.get_mut(node) {
        match field {
            Field::Name => n.name = value,
            Field::String => n.string = value,
            Field::Language => {
                if let Some(language) = value {
                    n.language = language;
                }
            }
        }
    }
    Ok(())
}

/// A step of the conversion, in the order FFmpeg's recursion does them.
enum Step {
    /// Convert the nodes `roots[..]` (or a node's children) under a key prefix.
    Convert(Vec<usize>, Option<String>),
    /// Set a key to a node's string (a node without a string removes the key).
    Set(String, Option<String>),
}

/// Converts one group's tags into `target` (`matroska_convert_tag`).
fn convert(group: &TagGroup, prefix: Option<&str>, target: &mut TagList) {
    let mut steps = vec![Step::Convert(group.roots.clone(), prefix.map(str::to_owned))];
    while let Some(step) = steps.pop() {
        match step {
            Step::Set(key, value) => target.set_opt(&key, value),
            Step::Convert(indexes, prefix) => {
                // Pushed in reverse so that the first node is done first, and each node's steps in reverse too.
                for &index in indexes.iter().rev() {
                    let Some(node) = group.nodes.get(index) else {
                        continue;
                    };
                    let Some(name) = &node.name else {
                        // "Skipping invalid tag with no TagName."
                        continue;
                    };
                    let mut key = match &prefix {
                        Some(prefix) => format!("{prefix}/{name}"),
                        None => name.clone(),
                    };
                    if key.len() >= 1024 {
                        target.complete = false;
                        continue;
                    }
                    let language = (node.language != "und").then_some(node.language.as_str());
                    let mut mine: Vec<Step> = Vec::new();
                    if node.default != 0 || language.is_none() {
                        mine.push(Step::Set(key.clone(), node.string.clone()));
                        if !node.children.is_empty() {
                            mine.push(Step::Convert(node.children.clone(), Some(key.clone())));
                        }
                    }
                    if let Some(language) = language {
                        key.push('-');
                        key.push_str(language);
                        if key.len() >= 1024 {
                            target.complete = false;
                            continue;
                        }
                        mine.push(Step::Set(key.clone(), node.string.clone()));
                        if !node.children.is_empty() {
                            mine.push(Step::Convert(node.children.clone(), Some(key)));
                        }
                    }
                    steps.extend(mine.into_iter().rev());
                }
            }
        }
    }
    rename_native_keys(target);
}

/// FFmpeg's `ff_mkv_metadata_conv`: `LEAD_PERFORMER` becomes `performer` and `PART_NUMBER` becomes `track` (any case).
/// The conversion rebuilds the dictionary allowing repeated keys, so a renamed key that meets another of its name keeps
/// both unless their values are equal; that case is not reproduced and marks the list incomplete.
fn rename_native_keys(list: &mut TagList) {
    let mut renamed: Vec<(String, String)> = Vec::with_capacity(list.entries.len());
    for (key, value) in std::mem::take(&mut list.entries) {
        let key = if key.eq_ignore_ascii_case("LEAD_PERFORMER") {
            "performer".to_owned()
        } else if key.eq_ignore_ascii_case("PART_NUMBER") {
            "track".to_owned()
        } else {
            key
        };
        // Repeated keys are kept unless key and value both repeat (`AV_DICT_MULTIKEY | AV_DICT_DEDUP`).
        if renamed.iter().any(|(k, v)| k.eq_ignore_ascii_case(&key) && *v == value) {
            continue;
        }
        if renamed.iter().any(|(k, _)| k.eq_ignore_ascii_case(&key)) {
            list.complete = false;
        }
        renamed.push((key, value));
    }
    list.entries = renamed;
}

/// Sends every group to the list it belongs to (`matroska_convert_tags`): the file, or the track with the `Targets`
/// `TagTrackUID`. Groups for chapters and attachments are left out; groups for a track the file does not have are dropped
/// like FFmpeg does.
pub fn apply(
    read: &ReadTags,
    format: &mut TagList,
    tracks: &mut [(u64, &mut TagList)],
    chapters: &mut [(u64, &mut TagList)],
) {
    if !read.complete {
        format.complete = false;
        for (_, list) in tracks.iter_mut() {
            list.complete = false;
        }
        for (_, list) in chapters.iter_mut() {
            list.complete = false;
        }
    }
    for group in &read.groups {
        if group.attachment_uid != 0 {
            continue;
        }
        if group.chapter_uid != 0 {
            for (uid, list) in chapters.iter_mut() {
                if *uid == group.chapter_uid {
                    convert(group, None, list);
                }
            }
            continue;
        }
        if group.track_uid != 0 {
            for (uid, list) in tracks.iter_mut() {
                if *uid == group.track_uid {
                    convert(group, None, list);
                }
            }
        } else {
            convert(group, group.target_type.as_deref(), format);
        }
    }
}
