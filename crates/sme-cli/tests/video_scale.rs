// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! VID-01b: `sme -y -i <in>.y4m -vf scale=W:H ...` is not served (the C-path scaler stays in `sme-media`, pending a speed
//! decision): the command goes to the fallback, and with no FFmpeg configured nothing is written and the exit code is
//! 125.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const SME: &str = env!("CARGO_BIN_EXE_sme");

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../corpus/golden/fixtures-video-scale")
        .join(name)
}

fn out(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("video_scale");
    std::fs::create_dir_all(&dir).expect("folder");
    let path = dir.join(name);
    let _ = std::fs::remove_file(&path);
    path
}

fn sme(args: &[&str]) -> Option<i32> {
    Command::new(SME)
        .args(args)
        .env_remove("SME_FFMPEG_PATH")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .expect("runs")
        .code()
}

#[test]
fn y4m_scale_goes_to_the_fallback_and_writes_nothing() {
    for (input, size, flags) in [
        ("testsrc2_64x48", "40:30", &["-f", "yuv4mpegpipe"][..]),
        (
            "mandelbrot_33x25",
            "67:51",
            &["-pix_fmt", "yuv420p", "-f", "yuv4mpegpipe"][..],
        ),
        ("noise_17x11", "5:3", &[][..]),
        ("testsrc2_64x48", "64:48", &["-pix_fmt:v", "yuv420p"][..]),
    ] {
        let target = out(&format!("{input}_{}.y4m", size.replace(':', "x")));
        let source = fixture(&format!("{input}.y4m"));
        let filter = format!("scale={size}");
        let mut args = vec![
            "-nostdin",
            "-v",
            "error",
            "-y",
            "-i",
            source.to_str().expect("utf-8"),
            "-vf",
            &filter,
        ];
        args.extend_from_slice(flags);
        args.push(target.to_str().expect("utf-8"));
        assert_eq!(sme(&args), Some(125), "{input} {size}");
        assert!(!target.exists(), "{input} {size}");
    }
}
