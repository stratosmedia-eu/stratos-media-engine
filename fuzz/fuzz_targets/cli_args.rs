// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target: the `sme` command line: arbitrary bytes split at NUL into arguments (lossy UTF-8, at most
//! 64), then the parser, the route and the remux plan, none of which opens a file. A panic or hang is a finding.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_cli::args::parse_with_program;
use sme_cli::remux_mode::plan;
use sme_cli::route::route_args;

fuzz_target!(|data: &[u8]| {
    let args: Vec<String> = data
        .split(|&b| b == 0)
        .take(64)
        .map(|a| String::from_utf8_lossy(a).into_owned())
        .collect();
    let _ = route_args(&args);
    if let Ok(command) = parse_with_program(&args) {
        let _ = plan(&command);
    }
});
