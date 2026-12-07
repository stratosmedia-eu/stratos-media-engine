// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The fallback runner (E-03, security.md): starts the configured FFmpeg with the original argument list and hands
//! over stdin, stdout and stderr. The program comes only from the `SME_FFMPEG_PATH` environment variable: there is
//! no search of `PATH`, a bare program name is refused, and a path that is `sme` itself (also through a symbolic or
//! hard link) is refused so the fallback can never loop. Arguments go through `Command::arg`, never a shell.
//!
//! **Process lifetime (O04 review):** on Unix `sme` does not spawn and wait: [`replace_process`] `exec`s FFmpeg in
//! place of `sme`. The server's process *is* FFmpeg then: the same PID, so SIGINT/SIGTERM/SIGKILL from the server
//! reach it directly (CLI-01 F20–F22), it can never be orphaned when the server kills `sme`, and the exit status
//! (code or signal) is FFmpeg's own. Elsewhere [`run`] spawns, waits and returns the child's code (Windows: a job
//! object that kills the child with `sme` is a follow-up).

use std::ffi::{OsStr, OsString};
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// The environment variable that names the FFmpeg to fall back to (set by the admin).
pub const ENV_FFMPEG_PATH: &str = "SME_FFMPEG_PATH";

/// Exit code of `sme` when the fallback cannot be started (configuration or start failure). Not an FFmpeg code; the
/// value is a placeholder may change (CLI-01-fallback-cases.md, "Uncertain").
pub const EXIT_FALLBACK_UNAVAILABLE: u8 = 125;

/// Why the fallback cannot run.
#[derive(Debug)]
pub enum FallbackError {
    /// `SME_FFMPEG_PATH` is not set or is empty.
    NotConfigured,
    /// The configured value is a bare name (it would make the system search `PATH`).
    NotAPath(OsString),
    /// The configured file does not exist or cannot be examined.
    Missing(PathBuf, io::Error),
    /// The configured path is `sme` itself.
    IsSelf(PathBuf),
    /// The configured file is not an executable file.
    NotExecutable(PathBuf),
    /// The program could not be started.
    Spawn(PathBuf, io::Error),
}

impl fmt::Display for FallbackError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotConfigured => write!(f, "{ENV_FFMPEG_PATH} is not set; no FFmpeg to fall back to"),
            Self::NotAPath(value) => write!(f, "{ENV_FFMPEG_PATH} must be a path with a directory, not {value:?}"),
            Self::Missing(path, err) => write!(f, "{}: {err}", path.display()),
            Self::IsSelf(path) => write!(f, "{}: refusing to run sme as its own fallback", path.display()),
            Self::NotExecutable(path) => write!(f, "{}: not an executable file", path.display()),
            Self::Spawn(path, err) => write!(f, "{}: cannot start: {err}", path.display()),
        }
    }
}

impl std::error::Error for FallbackError {}

#[cfg(unix)]
fn same_file(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (std::fs::metadata(a), std::fs::metadata(b)) {
        (Ok(x), Ok(y)) => x.dev() == y.dev() && x.ino() == y.ino(),
        _ => false,
    }
}

#[cfg(not(unix))]
fn same_file(a: &Path, b: &Path) -> bool {
    matches!((a.canonicalize(), b.canonicalize()), (Ok(x), Ok(y)) if x == y)
}

#[cfg(unix)]
fn is_executable(metadata: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn is_executable(metadata: &std::fs::Metadata) -> bool {
    metadata.is_file()
}

/// Checks the configured value and returns the program to start.
///
/// `configured` is the value of `SME_FFMPEG_PATH`; `own_exe` is the running `sme` (`std::env::current_exe`).
pub fn resolve(configured: Option<&OsStr>, own_exe: &Path) -> Result<PathBuf, FallbackError> {
    let Some(value) = configured.filter(|v| !v.is_empty()) else {
        return Err(FallbackError::NotConfigured);
    };
    let path = PathBuf::from(value);
    if path.components().count() < 2 {
        return Err(FallbackError::NotAPath(value.to_owned()));
    }
    let metadata = std::fs::metadata(&path).map_err(|err| FallbackError::Missing(path.clone(), err))?;
    if same_file(&path, own_exe) {
        return Err(FallbackError::IsSelf(path));
    }
    if !is_executable(&metadata) {
        return Err(FallbackError::NotExecutable(path));
    }
    Ok(path)
}

/// The exit code `sme` returns for a finished child: its own code, or 128 plus the signal that ended it.
fn exit_code(status: std::process::ExitStatus) -> u8 {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            return u8::try_from(128 + signal).unwrap_or(255);
        }
    }
    status.code().and_then(|c| u8::try_from(c & 0xFF).ok()).unwrap_or(255)
}

/// Replaces the running `sme` with `program` and `args` (Unix `exec`; stdin, stdout, stderr and the environment are
/// kept). Returns only when that fails. On other systems it runs the program with [`run`] and exits with its code.
pub fn replace_process(program: &Path, args: &[OsString]) -> FallbackError {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let err = Command::new(program).args(args).exec();
        FallbackError::Spawn(program.to_owned(), err)
    }
    #[cfg(not(unix))]
    {
        match run(program, args) {
            Ok(code) => std::process::exit(i32::from(code)),
            Err(err) => err,
        }
    }
}

/// Runs `program` with `args` (not including the program name) and the inherited stdin, stdout and stderr; waits for
/// it and returns its exit code (128 plus the signal number when a signal ended it).
pub fn run(program: &Path, args: &[OsString]) -> Result<u8, FallbackError> {
    let status = Command::new(program)
        .args(args)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
        .map_err(|err| FallbackError::Spawn(program.to_owned(), err))?;
    Ok(exit_code(status))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::{Mutex, PoisonError};

    /// Writing a script and starting a child must not overlap: a child forked while a script's write handle is open keeps
    /// the handle until its `exec`, and running that script then fails with "Text file busy". `run` forks inside
    /// the library, so these tests hold this lock for the whole write-and-run; the scripts are short.
    static SPAWN_GUARD: Mutex<()> = Mutex::new(());

    /// [`run`] with the spawn guard held.
    fn run_guarded(program: &Path, args: &[OsString]) -> Result<u8, FallbackError> {
        let _guard = SPAWN_GUARD.lock().unwrap_or_else(PoisonError::into_inner);
        run(program, args)
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sme-fallback-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create the test folder");
        dir
    }

    fn script(dir: &Path, name: &str, body: &str, mode: u32) -> PathBuf {
        let _guard = SPAWN_GUARD.lock().unwrap_or_else(PoisonError::into_inner);
        let path = dir.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).expect("write the fake program");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).expect("chmod");
        path
    }

    #[test]
    fn resolve_not_configured_or_empty_is_an_error() {
        let me = Path::new("/nonexistent/sme");
        assert!(matches!(resolve(None, me), Err(FallbackError::NotConfigured)));
        assert!(matches!(
            resolve(Some(OsStr::new("")), me),
            Err(FallbackError::NotConfigured)
        ));
    }

    #[test]
    fn resolve_bare_name_is_refused_so_path_is_never_searched() {
        assert!(matches!(
            resolve(Some(OsStr::new("ffmpeg")), Path::new("/x/sme")),
            Err(FallbackError::NotAPath(_))
        ));
    }

    #[test]
    fn resolve_missing_file_is_an_error() {
        let result = resolve(Some(OsStr::new("/nonexistent/dir/ffmpeg")), Path::new("/x/sme"));
        assert!(matches!(result, Err(FallbackError::Missing(..))));
    }

    #[test]
    fn resolve_file_without_execute_bit_is_refused() {
        let dir = temp_dir("noexec");
        let fake = script(&dir, "ffmpeg", "exit 0", 0o644);
        assert!(matches!(
            resolve(Some(fake.as_os_str()), Path::new("/x/sme")),
            Err(FallbackError::NotExecutable(_))
        ));
        std::fs::remove_dir_all(dir).expect("clean up");
    }

    #[test]
    fn resolve_own_executable_link_and_hard_link_are_refused() {
        let dir = temp_dir("self");
        let me = script(&dir, "sme", "exit 0", 0o755);
        let link = dir.join("link-to-sme");
        std::os::unix::fs::symlink(&me, &link).expect("symlink");
        let hard = dir.join("hard-link-to-sme");
        std::fs::hard_link(&me, &hard).expect("hard link");
        for candidate in [&me, &link, &hard] {
            assert!(
                matches!(resolve(Some(candidate.as_os_str()), &me), Err(FallbackError::IsSelf(_))),
                "{candidate:?}"
            );
        }
        std::fs::remove_dir_all(dir).expect("clean up");
    }

    #[test]
    fn resolve_executable_file_is_accepted() {
        let dir = temp_dir("ok");
        let fake = script(&dir, "ffmpeg", "exit 0", 0o755);
        assert_eq!(
            resolve(Some(fake.as_os_str()), Path::new("/x/sme")).expect("accepted"),
            fake
        );
        std::fs::remove_dir_all(dir).expect("clean up");
    }

    #[test]
    fn run_returns_the_child_exit_code_and_128_plus_signal() {
        let dir = temp_dir("run");
        let exit8 = script(&dir, "exit8", "exit 8", 0o755);
        let killed = script(&dir, "killed", "kill -9 $$", 0o755);
        assert_eq!(run_guarded(&exit8, &[]).expect("runs"), 8);
        assert_eq!(run_guarded(&killed, &[]).expect("runs"), 137);
        std::fs::remove_dir_all(dir).expect("clean up");
    }

    #[test]
    fn run_passes_each_argument_unchanged_without_a_shell() {
        let dir = temp_dir("args");
        let out = dir.join("argv.txt");
        let fake = script(
            &dir,
            "ffmpeg",
            &format!("for a in \"$@\"; do printf '%s\\n' \"$a\"; done > '{}'", out.display()),
            0o755,
        );
        let args: Vec<OsString> = ["-i", "a b;c.mkv", "$HOME/*.mkv", "$(id)", "", "--", "-weird.mkv"]
            .iter()
            .map(OsString::from)
            .collect();
        assert_eq!(run_guarded(&fake, &args).expect("runs"), 0);
        let seen = std::fs::read_to_string(&out).expect("argv file");
        assert_eq!(seen, "-i\na b;c.mkv\n$HOME/*.mkv\n$(id)\n\n--\n-weird.mkv\n");
        std::fs::remove_dir_all(dir).expect("clean up");
    }

    #[test]
    fn run_unstartable_program_is_a_spawn_error() {
        let dir = temp_dir("spawn");
        let broken = dir.join("broken");
        {
            let _guard = SPAWN_GUARD.lock().unwrap_or_else(PoisonError::into_inner);
            std::fs::write(&broken, "not a program").expect("write");
            std::fs::set_permissions(&broken, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        }
        assert!(matches!(run_guarded(&broken, &[]), Err(FallbackError::Spawn(..))));
        std::fs::remove_dir_all(dir).expect("clean up");
    }
}
