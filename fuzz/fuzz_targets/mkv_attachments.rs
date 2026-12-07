// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target: Matroska `Attachments` reader and streaming `copy_attachment_data` (SUB-05) on arbitrary bytes.
//! Every call returns cleanly without panic, hang, or runaway allocation.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::matroska::attachments::{ReadAttachments, copy_attachment_data, read_attachments};
use sme_media::matroska::ebml::read_header;
use sme_media::matroska::probe::probe_detailed;
use sme_media::source::SliceSource;

fuzz_target!(|data: &[u8]| {
    let mut source = SliceSource::new(data);
    if let Ok(header) = read_header(&mut source, 0, data.len() as u64) {
        let mut out = ReadAttachments::default();
        if read_attachments(&mut source, &header, &mut out).is_ok() {
            for att in &out.files {
                let mut sink = std::io::sink();
                let _ = copy_attachment_data(&mut source, att, &mut sink);
            }
        }
    }
    let mut source = SliceSource::new(data);
    if let Ok(probed) = probe_detailed(&mut source) {
        for att in &probed.attachments.files {
            let mut sink = std::io::sink();
            let _ = copy_attachment_data(&mut source, att, &mut sink);
        }
    }
});
