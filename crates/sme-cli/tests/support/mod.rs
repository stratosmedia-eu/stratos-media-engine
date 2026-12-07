// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Test helpers that keep a script from being "busy" when it is run (ETXTBSY).
//!
//! The failure: a test thread writes a fake `ffmpeg` script, another test thread forks a child while that write handle is
//! open, the child carries a copy of the handle until it has run `exec`, and the first thread's `exec` of the finished script
//! then fails with "Text file busy" (`ExecutableFileBusy`). Rust's `Command::spawn` returns only after the child has run
//! `exec` (the close-on-exec handle is gone by then), so the race cannot happen when **writing a script** and **starting a
//! child** never overlap in time. Both take [`GUARD`]; the lock is held for the write and for the `spawn()` call itself,
//! never while a child runs.

use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Child, Command, Output, Stdio};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// Taken for every script write and every child start of the test binary.
pub static GUARD: Mutex<()> = Mutex::new(());

/// Takes the guard; a test that panicked while holding it does not stop the others.
pub fn lock() -> MutexGuard<'static, ()> {
    GUARD.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Writes an executable script (`mode` is the permission bits) with no child being started meanwhile.
pub fn write_executable(path: &Path, contents: impl AsRef<[u8]>, mode: u32) {
    let _guard = lock();
    std::fs::write(path, contents).expect("write the script");
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).expect("chmod the script");
}

/// `Command` methods that start the child under the guard.
pub trait Locked {
    /// Like [`Command::spawn`], with the guard held for the call.
    fn spawn_locked(&mut self) -> io::Result<Child>;

    /// Like [`Command::output`] (stdout and stderr captured, stdin closed), starting the child under the guard.
    fn output_locked(&mut self) -> io::Result<Output>;
}

impl Locked for Command {
    fn spawn_locked(&mut self) -> io::Result<Child> {
        let _guard = lock();
        self.spawn()
    }

    fn output_locked(&mut self) -> io::Result<Output> {
        self.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        self.spawn_locked()?.wait_with_output()
    }
}
