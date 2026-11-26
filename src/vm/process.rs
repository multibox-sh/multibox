//! Helpers for the detached helper processes behind a VM (krunkit,
//! gvproxy): spawning them, and checking and stopping them by pid.

use std::fs::OpenOptions;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use rustix::process::{Pid, Signal, kill_process, test_kill_process};

use crate::argv;
use crate::exec::run;

const POLL: Duration = Duration::from_millis(100);

/// Spawn `cmd` in the background with stdin from /dev/null and output
/// appended to `log`.
pub fn spawn(mut cmd: Command, log: &Path) -> Result<Child> {
    let program = cmd.get_program().to_string_lossy().into_owned();
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(log)
        .with_context(|| format!("Can't open {}", log.display()))?;
    cmd.stdin(Stdio::null())
        .stdout(file.try_clone()?)
        .stderr(file)
        // Keep terminal signals (Ctrl-C) away from the VM.
        .process_group(0)
        .spawn()
        .with_context(|| format!("Failed to run {program}"))
}

/// `pid` if it is a live process running the program `name`; guards
/// against the pid having been reused (e.g. after a reboot).
pub fn check(pid: u32, name: &str) -> Option<Pid> {
    let pid = Pid::from_raw(pid.try_into().ok()?)?;
    test_kill_process(pid).ok()?;
    let comm = run(&argv![
        "ps",
        "-o",
        "comm=",
        "-p",
        pid.as_raw_nonzero().to_string()
    ])
    .ok()?;
    Path::new(comm.trim())
        .file_name()
        .is_some_and(|n| n == name)
        .then_some(pid)
}

pub fn alive(pid: Pid) -> bool {
    test_kill_process(pid).is_ok()
}

/// Wait up to `timeout` for `pid` to exit; true if it did.
pub fn wait_exit(pid: Pid, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while alive(pid) {
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(POLL);
    }
    true
}

/// Send `signal`, then SIGKILL if the process hasn't exited after `timeout`.
pub fn terminate(pid: Pid, signal: Signal, timeout: Duration) {
    let _ = kill_process(pid, signal);
    if !wait_exit(pid, timeout) {
        kill(pid);
    }
}

pub fn kill(pid: Pid) {
    let _ = kill_process(pid, Signal::KILL);
    wait_exit(pid, Duration::from_secs(5));
}
