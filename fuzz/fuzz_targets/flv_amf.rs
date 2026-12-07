// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target for `flv_amf::parse_on_metadata` on AMF0 `onMetaData` payloads.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::flv_amf::parse_on_metadata;

fuzz_target!(|data: &[u8]| {
    let _ = parse_on_metadata(data);
});
