// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The `sme` program and its fallback runner (cases F01–F29) with a fake FFmpeg
//! (a shell script in a temporary folder). F20/F21 hold because the fallback replaces `sme` (exec), so signals reach
//! FFmpeg directly. A child that never exits (F24) is stopped by `q` (F18) or by the server's own kill: `sme` adds
//! no timeout of its own (FFmpeg has none either), and with exec there is no second process to leave behind. The tests
//! that wait for a child do so with a deadline ([`SIGNAL_DEADLINE`]) and fail instead of hanging.

#![cfg(unix)]

mod support;

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, ExitStatus, Output, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use support::Locked;

const SME: &str = env!("CARGO_BIN_EXE_sme");

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("sme-fb-it-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create the test folder");
        Self(dir)
    }

    fn script(&self, name: &str, body: &str) -> PathBuf {
        self.script_with_mode(name, body, 0o755)
    }

    fn script_with_mode(&self, name: &str, body: &str, mode: u32) -> PathBuf {
        let path = self.0.join(name);
        support::write_executable(&path, format!("#!/bin/sh\n{body}\n"), mode);
        path
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Runs `sme` with the fake as the configured FFmpeg; stdin is closed.
fn sme(fake: Option<&Path>, args: &[&str]) -> Output {
    let mut command = Command::new(SME);
    command.args(args).stdin(Stdio::null());
    match fake {
        Some(path) => command.env("SME_FFMPEG_PATH", path),
        None => command.env_remove("SME_FFMPEG_PATH"),
    };
    command.output_locked().expect("start sme")
}

fn code(output: &Output) -> i32 {
    output.status.code().expect("sme exits normally")
}

const ARGV_PRINTER: &str = r#"for a in "$@"; do printf '%s\n' "$a"; done"#;

#[test]
fn f01_f04_arguments_reach_the_child_as_a_list_without_expansion() {
    let dir = Dir::new("argv");
    let fake = dir.script("ffmpeg", ARGV_PRINTER);
    let args = [
        "-i",
        "a b;c.mkv",
        "-c",
        "copy",
        "$HOME/*.mkv",
        "$(id)",
        "-metadata",
        "title=",
        "",
        "-i",
        "--",
        "-weird.mkv",
    ];

    let out = sme(Some(&fake), &args);

    assert_eq!(code(&out), 0);
    assert_eq!(String::from_utf8_lossy(&out.stdout), format!("{}\n", args.join("\n")));
}

#[test]
fn f06_the_path_comes_from_the_environment_variable() {
    let dir = Dir::new("env");
    let fake = dir.script("ffmpeg", "echo fake-ran");

    let out = sme(Some(&fake), &["-bogus"]);

    assert_eq!(String::from_utf8_lossy(&out.stdout), "fake-ran\n");
}

#[test]
fn f07_no_path_search_when_nothing_is_configured() {
    let dir = Dir::new("nopath");
    let marker = dir.0.join("started");
    dir.script("ffmpeg", &format!("touch '{}'", marker.display()));

    let out = Command::new(SME)
        .arg("-bogus")
        .env_remove("SME_FFMPEG_PATH")
        .env("PATH", &dir.0)
        .stdin(Stdio::null())
        .output_locked()
        .expect("start sme");

    assert_ne!(code(&out), 0);
    assert!(!marker.exists(), "a program named ffmpeg on PATH was started");
    assert!(String::from_utf8_lossy(&out.stderr).contains("SME_FFMPEG_PATH"));
}

#[test]
fn f07_a_bare_program_name_in_the_variable_is_refused() {
    let dir = Dir::new("bare");
    let marker = dir.0.join("started");
    dir.script("ffmpeg", &format!("touch '{}'", marker.display()));

    let out = Command::new(SME)
        .arg("-bogus")
        .env("SME_FFMPEG_PATH", "ffmpeg")
        .env("PATH", &dir.0)
        .stdin(Stdio::null())
        .output_locked()
        .expect("start sme");

    assert_ne!(code(&out), 0);
    assert!(!marker.exists());
}

#[test]
fn f08_a_missing_configured_file_fails_closed() {
    let out = sme(Some(Path::new("/nonexistent/dir/ffmpeg")), &["-bogus"]);

    assert_eq!(code(&out), 125);
    assert!(!out.stderr.is_empty());
}

#[test]
fn f09_f11_sme_refuses_to_run_itself_also_through_a_link() {
    let dir = Dir::new("self");
    let link = dir.0.join("ffmpeg-link");
    std::os::unix::fs::symlink(SME, &link).expect("symlink");
    for target in [Path::new(SME), link.as_path()] {
        let out = sme(Some(target), &["-bogus"]);

        assert_eq!(code(&out), 125, "{target:?}");
        assert!(String::from_utf8_lossy(&out.stderr).contains("refusing"));
    }
}

#[test]
fn f10_a_file_without_the_execute_bit_is_refused() {
    let dir = Dir::new("noexec");
    let fake = dir.script_with_mode("ffmpeg", "echo no", 0o644);

    let out = sme(Some(&fake), &["-bogus"]);

    assert_eq!(code(&out), 125);
    assert!(out.stdout.is_empty());
}

#[test]
fn f05_the_command_line_cannot_choose_the_program() {
    use std::os::unix::process::CommandExt;
    let dir = Dir::new("setting");
    let fake = dir.script("ffmpeg", "echo configured-child");
    let other = dir.script("other", "echo other-program");

    // The program name on the command line (argv[0]) and an argument naming another program do not change the path.
    let out = Command::new(SME)
        .arg0(&other)
        .arg(&other)
        .env("SME_FFMPEG_PATH", &fake)
        .stdin(Stdio::null())
        .output_locked()
        .expect("start sme");

    assert_eq!(code(&out), 0);
    assert_eq!(out.stdout, b"configured-child\n");
}

#[test]
fn f12_f15_the_child_exit_code_passes_through() {
    let dir = Dir::new("exit");
    for wanted in [0, 1, 8, 234] {
        let fake = dir.script("ffmpeg", &format!("exit {wanted}"));

        assert_eq!(code(&sme(Some(&fake), &["-bogus"])), wanted);
    }
}

#[test]
fn f16_f17_stdout_and_stderr_pass_through_byte_for_byte() {
    let dir = Dir::new("streams");
    let fake = dir.script(
        "ffmpeg",
        r"printf 'ffmpeg version 8\n'; printf 'banner\nframe=1\rframe=2\r\n' >&2",
    );

    let out = sme(Some(&fake), &["-bogus"]);

    assert_eq!(out.stdout, b"ffmpeg version 8\n");
    assert_eq!(out.stderr, b"banner\nframe=1\rframe=2\r\n");
}

#[test]
fn f18_stdin_reaches_the_child() {
    let dir = Dir::new("stdin");
    let fake = dir.script(
        "ffmpeg",
        r#"read line; echo "got:$line"; [ "$line" = q ] && exit 0; exit 3"#,
    );
    let mut child = Command::new(SME)
        .arg("-bogus")
        .env("SME_FFMPEG_PATH", &fake)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn_locked()
        .expect("start sme");
    child.stdin.take().expect("stdin").write_all(b"q\n").expect("write q");

    let out = child.wait_with_output().expect("wait");

    assert_eq!(String::from_utf8_lossy(&out.stdout), "got:q\n");
    assert_eq!(code(&out), 0);
}

#[test]
fn f19_closed_stdin_does_not_block() {
    let dir = Dir::new("closed");
    let fake = dir.script("ffmpeg", "exit 0");

    assert_eq!(code(&sme(Some(&fake), &["-bogus"])), 0);
}

#[test]
fn f22_a_killed_child_ends_sme_with_the_same_signal() {
    let dir = Dir::new("killed");
    let fake = dir.script("ffmpeg", "kill -9 $$");

    // The fallback replaces `sme` (exec), so the server sees the signal itself, as with FFmpeg; a shell reports 137.
    let out = sme(Some(&fake), &["-bogus"]);
    assert_eq!(std::os::unix::process::ExitStatusExt::signal(&out.status), Some(9));
}

#[test]
fn f24_a_child_that_never_exits_is_ended_by_the_servers_kill_without_an_orphan() {
    use std::os::unix::process::ExitStatusExt;
    let dir = Dir::new("forever");
    // Prints its process id, then never exits on its own (exec keeps the same process id for the sleep).
    let fake = dir.script("ffmpeg", "echo $$; exec sleep 1000");
    let mut child = Command::new(SME)
        .arg("-bogus")
        .env("SME_FFMPEG_PATH", &fake)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn_locked()
        .expect("start sme");
    let mut line = String::new();
    std::io::BufReader::new(child.stdout.take().expect("piped"))
        .read_line(&mut line)
        .expect("the fake started");

    // The fallback is the `sme` process itself, so killing `sme` (what the server does) ends the child: nothing is
    // left running.
    assert_eq!(line.trim(), child.id().to_string());
    send_signal(child.id(), "KILL");
    assert_eq!(
        wait_with_deadline(&mut child, SIGNAL_DEADLINE, "SIGKILL").signal(),
        Some(9)
    );
}

/// How long a step of a signal test may take before the test gives up: far above the 0.1 s it takes on an idle machine
/// and the few seconds under a load of 50, far below "hung" (the old test blocked a gate for over 20 minutes).
const SIGNAL_DEADLINE: Duration = Duration::from_secs(60);

/// A fake FFmpeg that ends with code 255 on SIGINT or SIGTERM, as FFmpeg does (CLI-02 X-03), and otherwise never ends.
/// Like FFmpeg it installs its handlers unconditionally, so it catches the signals also when it started with them
/// ignored. A shell `trap` cannot do that: a non-interactive shell silently keeps a signal ignored that was ignored when
/// it started (POSIX), and a gate launched as a background job (`cmd &` in a script) or under `nohup` passes SIGINT
/// ignored down to every child, so the old fake (`trap 'exit 255' INT TERM`) never ended (a known gap). Its first line is `ready` and the dispositions
/// it found for INT and TERM.
const SIGNAL_FAKE: &str = r#"exec perl -e 'my @was = map { $SIG{$_} // "DEFAULT" } qw(INT TERM); $SIG{INT} = $SIG{TERM} = sub { exit 255 }; $| = 1; print "ready @was\n"; sleep 1 while 1;'"#;

/// Kills `child` (it may have ended already) and reaps it, so a failing test leaves nothing running.
fn kill_and_reap(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

/// Starts `command` (which ends up as `sme` with a fake fallback) with stdout piped and returns it with the first line
/// the fake printed. Fails, with the child killed, when no line arrives within [`SIGNAL_DEADLINE`].
fn start_until_ready(command: &mut Command) -> (Child, BufReader<ChildStdout>, String) {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn_locked()
        .expect("start sme");
    let Some(stdout) = child.stdout.take() else {
        kill_and_reap(&mut child);
        panic!("stdout is piped");
    };
    // A pipe read cannot time out, so it runs on its own thread; killing the child closes the pipe and ends the read.
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        let read = reader.read_line(&mut line).map(|_| line);
        let _ = sender.send((read, reader));
    });
    match receiver.recv_timeout(SIGNAL_DEADLINE) {
        Ok((Ok(line), reader)) => (child, reader, line),
        Ok((Err(err), _)) => {
            kill_and_reap(&mut child);
            panic!("reading the fake's first line failed: {err}");
        }
        Err(_) => {
            kill_and_reap(&mut child);
            panic!("the fake printed nothing within {SIGNAL_DEADLINE:?}; sme was killed");
        }
    }
}

/// Waits until `child` ends; after `deadline` it is killed and the test fails naming `what` instead of hanging. Polls
/// every 10 ms: std has no wait with a timeout, and a poll that ends at a deadline cannot block a gate.
fn wait_with_deadline(child: &mut Child, deadline: Duration, what: &str) -> ExitStatus {
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status,
            Ok(None) if started.elapsed() < deadline => std::thread::sleep(Duration::from_millis(10)),
            Ok(None) => {
                kill_and_reap(child);
                panic!("{what}: sme did not end within {deadline:?}; it was killed");
            }
            Err(err) => {
                kill_and_reap(child);
                panic!("{what}: waiting for sme failed: {err}");
            }
        }
    }
}

fn send_signal(pid: u32, signal: &str) {
    let mut kill = Command::new("kill")
        .arg(format!("-{signal}"))
        .arg(pid.to_string())
        .spawn_locked()
        .expect("run kill");
    let status = wait_with_deadline(&mut kill, SIGNAL_DEADLINE, "kill");
    assert!(status.success());
}

/// Sends SIGINT and then SIGTERM to `sme` started by `command` (one run each); each must end with the fake's 255.
/// Returns the first line of each run.
fn signals_end_the_fallback_with_255(mut command: impl FnMut() -> Command) -> Vec<String> {
    let mut lines = Vec::new();
    for signal in ["INT", "TERM"] {
        let (mut child, _stdout, line) = start_until_ready(&mut command());
        if !line.starts_with("ready ") {
            kill_and_reap(&mut child);
            panic!("{signal}: the fake did not start: {line:?}");
        }
        send_signal(child.id(), signal);
        let status = wait_with_deadline(&mut child, SIGNAL_DEADLINE, &format!("SIG{signal}"));
        assert_eq!(status.code(), Some(255), "{signal}");
        lines.push(line);
    }
    lines
}

#[test]
fn f20_f21_sigint_and_sigterm_to_sme_reach_the_fallback() {
    let dir = Dir::new("signals");
    let fake = dir.script("ffmpeg", SIGNAL_FAKE);
    signals_end_the_fallback_with_255(|| {
        let mut command = Command::new(SME);
        command.args(["-i", "in.mkv"]).env("SME_FFMPEG_PATH", &fake);
        command
    });
}

/// A server (or a gate) may start `sme` with SIGINT and SIGTERM ignored, as a background job of a script
/// does. FFmpeg catches them anyway; with exec the fallback gets them as they came, so it ends the same way. The old
/// shell fake hung here for good; the deadline turns any such hang into a failure.
#[test]
fn f20_f21_signals_reach_the_fallback_also_when_sme_starts_with_them_ignored() {
    let dir = Dir::new("signals-ignored");
    let fake = dir.script("ffmpeg", SIGNAL_FAKE);
    let lines = signals_end_the_fallback_with_255(|| {
        // `trap ''` ignores the signals, and `exec` keeps the same process for `sme` and then for the fake.
        let mut command = Command::new("/bin/sh");
        command
            .args(["-c", r#"trap '' INT TERM; exec "$0" -i in.mkv"#, SME])
            .env("SME_FFMPEG_PATH", &fake);
        command
    });
    // Proves the case was the one under test: the fake started with both signals ignored.
    assert_eq!(lines, ["ready IGNORE IGNORE\n", "ready IGNORE IGNORE\n"]);
}

#[test]
fn a_handled_family_without_an_engine_runs_through_the_fallback_unchanged() {
    let dir = Dir::new("handled");
    let fake = dir.script("ffmpeg", ARGV_PRINTER);

    let out = sme(Some(&fake), REMUX_ARGS);

    assert_eq!(code(&out), 0);
    let expected: String = REMUX_ARGS.iter().map(|a| format!("{a}\n")).collect();
    assert_eq!(String::from_utf8_lossy(&out.stdout), expected);
}

#[test]
fn f23_ten_megabytes_on_stderr_do_not_deadlock() {
    let dir = Dir::new("flood");
    let fake = dir.script("ffmpeg", "head -c 10485760 /dev/zero >&2");

    let out = sme(Some(&fake), &["-bogus"]);

    assert_eq!(code(&out), 0);
    assert_eq!(out.stderr.len(), 10_485_760);
}

#[test]
fn f25_f27_output_paths_are_given_unchanged_and_existing_files_survive_a_failed_child() {
    let dir = Dir::new("outputs");
    let existing = dir.0.join("x.mkv");
    std::fs::write(&existing, b"keep me").expect("write");
    let fake = dir.script("ffmpeg", &format!("{ARGV_PRINTER}; exit 1"));
    let path = existing.to_str().expect("utf-8 path");

    let out = sme(Some(&fake), &["-i", "in.mkv", "-c", "copy", path]);

    assert_eq!(code(&out), 1);
    assert!(String::from_utf8_lossy(&out.stdout).ends_with(&format!("{path}\n")));
    assert_eq!(std::fs::read(&existing).expect("still there"), b"keep me");
    assert_eq!(
        std::fs::read_dir(&dir.0).expect("list").count(),
        2,
        "sme created no file"
    );
}

/// A remux of a shape the router calls "handled" (the direct-stream HLS family).
const REMUX_ARGS: &[&str] = &[
    "-nostdin",
    "-i",
    "in.mkv",
    "-map",
    "0:v:0",
    "-map",
    "0:a:0",
    "-codec:v:0",
    "copy",
    "-codec:a:0",
    "copy",
    "-f",
    "hls",
    "-hls_segment_type",
    "fmp4",
    "-hls_segment_options",
    "movflags=+frag_discont+skip_sidx",
    "out.m3u8",
];

#[test]
fn a_handled_family_without_a_configured_ffmpeg_fails_closed() {
    // No engine and no fallback: a short reason and exit 125, never a guess.
    let out = sme(None, REMUX_ARGS);

    assert_eq!(code(&out), 125);
    assert!(String::from_utf8_lossy(&out.stderr).contains("SME_FFMPEG_PATH"));
}

#[test]
fn without_a_configured_ffmpeg_version_answers_with_smes_own_version() {
    let out = sme(None, &["-version"]);

    assert_eq!(code(&out), 0);
    assert!(String::from_utf8_lossy(&out.stdout).starts_with("sme "));
}

fn reference_ffmpeg() -> Option<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let sub = Path::new("tools/reference/jellyfin-ffmpeg-8.1.3-2/ffmpeg");
    [root.join(sub), root.join("../../..").join(sub)]
        .into_iter()
        .find(|p| p.is_file())
}

#[test]
fn f28_f29_the_reference_build_through_the_fallback() {
    let Some(reference) = reference_ffmpeg() else {
        eprintln!("skipped: the reference build (tools/reference) is not on this machine");
        return;
    };

    let version = sme(Some(&reference), &["-version"]);
    assert_eq!(code(&version), 0);
    assert!(String::from_utf8_lossy(&version.stdout).starts_with("ffmpeg version"));

    let unknown = sme(Some(&reference), &["-unknown_option", "1"]);
    assert_eq!(code(&unknown), 8);
    assert!(!unknown.stderr.is_empty());
}

#[test]
fn capability_queries_through_the_reference_build_are_byte_identical() {
    let Some(reference) = reference_ffmpeg() else {
        eprintln!("skipped: the reference build (tools/reference) is not on this machine");
        return;
    };
    let queries: [&[&str]; 6] = [
        &["-version"],
        &["-encoders"],
        &["-decoders"],
        &["-filters"],
        &["-hwaccels"],
        &["-h", "filter=scale_vaapi"],
    ];
    for query in queries {
        let direct = Command::new(&reference)
            .args(query)
            .stdin(Stdio::null())
            .output_locked()
            .expect("run the reference");
        let through = sme(Some(&reference), query);
        assert_eq!(through.status.code(), direct.status.code(), "{query:?}");
        assert_eq!(through.stdout, direct.stdout, "{query:?}: stdout differs");
        assert_eq!(through.stderr, direct.stderr, "{query:?}: stderr differs");
    }
}
