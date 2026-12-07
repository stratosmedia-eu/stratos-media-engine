// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target for `hevc_sei::decode_mastering_display_info` and `decode_content_light_info` on SEI payloads.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::hevc_sei::{decode_content_light_info, decode_mastering_display_info};

fuzz_target!(|data: &[u8]| {
    let _ = decode_mastering_display_info(data);
    let _ = decode_content_light_info(data);
});
