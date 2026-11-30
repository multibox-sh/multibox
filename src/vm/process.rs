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

/// The host's physical memory, in bytes.
pub fn physical_memory() -> Result<u64> {
    if cfg!(target_os = "macos") {
        let out = run(&argv!["sysctl", "-n", "hw.memsize"])?;
        return out
            .trim()
            .parse()
            .with_context(|| format!("Bad hw.memsize '{}'", out.trim()));
    }
    let meminfo = std::fs::read_to_string("/proc/meminfo").context("Can't read /proc/meminfo")?;
    meminfo
        .lines()
        .find_map(|l| l.strip_prefix("MemTotal:"))
        .and_then(|v| v.trim().strip_suffix("kB"))
        .and_then(|kb| kb.trim().parse::<u64>().ok())
        .map(|kb| kb * 1024)
        .context("No MemTotal in /proc/meminfo")
}

/// Spawn `cmd` in the background with stdin from /dev/null and output
/// appended to `log`, in a process group of its own (so that Ctrl-C in
/// the terminal doesn't reach it).
pub fn spawn(mut cmd: Command, log: &Path) -> Result<Child> {
    cmd.process_group(0);
    spawn_logged(cmd, log)
}

/// Like [`spawn`], but in a session of its own, detached from the
/// terminal (so that closing the terminal doesn't send it SIGHUP).
pub fn spawn_detached(mut cmd: Command, log: &Path) -> Result<Child> {
    // SAFETY: setsid is async-signal-safe.
    unsafe {
        cmd.pre_exec(|| {
            rustix::process::setsid()?;
            Ok(())
        });
    }
    spawn_logged(cmd, log)
}

fn spawn_logged(mut cmd: Command, log: &Path) -> Result<Child> {
    let program = cmd.get_program().to_string_lossy().into_owned();
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(log)
        .with_context(|| format!("Can't open {}", log.display()))?;
    cmd.stdin(Stdio::null())
        .stdout(file.try_clone()?)
        .stderr(file)
        .spawn()
        .with_context(|| format!("Failed to run {program}"))
}

/// `pid` if it is a live process running the program `name`; guards
/// against the pid having been reused (e.g. after a reboot).
pub fn check(pid: u32, name: &str) -> Option<Pid> {
    let pid = Pid::from_raw(pid.try_into().ok()?)?;
    test_kill_process(pid).ok()?;
    (program(pid)? == name).then_some(pid)
}

/// The file name of the program `pid` is running.
#[cfg(target_os = "linux")]
fn program(pid: Pid) -> Option<String> {
    // Not ps's comm, which Linux truncates to 15 bytes (so
    // "qemu-system-aarch64" is "qemu-system-aar").
    let exe = std::fs::read_link(format!("/proc/{}/exe", pid.as_raw_nonzero())).ok()?;
    let name = exe.file_name()?.to_str()?;
    // An executable replaced since it started (e.g. by a package update).
    Some(name.strip_suffix(" (deleted)").unwrap_or(name).to_string())
}

/// The file name of the program `pid` is running.
#[cfg(not(target_os = "linux"))]
fn program(pid: Pid) -> Option<String> {
    let comm = run(&argv![
        "ps",
        "-o",
        "comm=",
        "-p",
        pid.as_raw_nonzero().to_string()
    ])
    .ok()?;
    Some(Path::new(comm.trim()).file_name()?.to_str()?.to_string())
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

pub fn kill(pid: Pid) {
    let _ = kill_process(pid, Signal::KILL);
    wait_exit(pid, Duration::from_secs(5));
}
