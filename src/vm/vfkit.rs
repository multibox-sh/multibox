//! macOS backend: vfkit (Virtualization.framework).
//!
//! vfkit runs detached in the background; its pid is kept in the VM
//! directory.

use std::fs::{self, OpenOptions};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use rustix::process::{Pid, Signal, kill_process, test_kill_process};

use super::{ISO, VmRecord, VmState, dhcp};
use crate::argv;
use crate::exec::{command, find_exe, run};
use crate::paths::Dirs;

const DISK: &str = "disk.raw";
const EFI_VARS: &str = "efi-vars";
const PID: &str = "vfkit.pid";
const LOG: &str = "vfkit.log";
const SERIAL_LOG: &str = "serial.log";
const STOP_TIMEOUT: Duration = Duration::from_secs(15);

pub fn check_prerequisites() -> Result<()> {
    find_exe("vfkit").context("vfkit is required (brew install vfkit)")?;
    find_exe("hdiutil")?;
    // The EFI bootloader needs macOS 13 or later.
    let version = run(&argv!["sw_vers", "-productVersion"])?;
    let major: u32 = version
        .trim()
        .split('.')
        .next()
        .and_then(|m| m.parse().ok())
        .unwrap_or(0);
    if major < 13 {
        bail!(
            "vfkit with EFI boot requires macOS 13 or later (this is {})",
            version.trim()
        );
    }
    Ok(())
}

pub fn create(dirs: &Dirs, rec: &VmRecord, base: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let disk = rec.dir(dirs).join(DISK);
    eprintln!("Creating disk...");
    // std::fs::copy makes an APFS clone when possible.
    fs::copy(base, &disk).with_context(|| format!("Can't copy {}", base.display()))?;
    fs::set_permissions(&disk, fs::Permissions::from_mode(0o644))?;
    launch(dirs, rec)
}

fn launch(dirs: &Dirs, rec: &VmRecord) -> Result<()> {
    let dir = rec.dir(dirs);
    let mac = rec.mac.as_deref().context("VM record has no MAC address")?;
    let path = |name: &str| dir.join(name).display().to_string();
    let args = argv![
        find_exe("vfkit")?,
        "--cpus",
        "2",
        "--memory",
        "4096",
        "--bootloader",
        format!("efi,variable-store={},create", path(EFI_VARS)),
        "--device",
        format!("virtio-blk,path={}", path(DISK)),
        "--device",
        format!("virtio-blk,path={}", path(ISO)),
        "--device",
        format!("virtio-net,nat,mac={mac}"),
        "--device",
        "virtio-rng",
        "--device",
        format!("virtio-serial,logFilePath={}", path(SERIAL_LOG)),
    ];
    let log_path = dir.join(LOG);
    let log = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
        .with_context(|| format!("Can't open {}", log_path.display()))?;
    let mut child = command(&args)
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log)
        // Keep terminal signals (Ctrl-C) away from the VM.
        .process_group(0)
        .spawn()
        .context("Failed to run vfkit")?;
    fs::write(dir.join(PID), format!("{}\n", child.id()))?;

    std::thread::sleep(Duration::from_secs(1));
    if let Some(status) = child.try_wait()? {
        let _ = fs::remove_file(dir.join(PID));
        bail!("vfkit exited ({status}); see {}", log_path.display());
    }
    eprintln!("Started VM '{}' (vfkit pid {})", rec.slug, child.id());
    Ok(())
}

fn pid_file(dirs: &Dirs, rec: &VmRecord) -> PathBuf {
    rec.dir(dirs).join(PID)
}

/// The pid of the VM's vfkit process, if it is running.
fn running_pid(dirs: &Dirs, rec: &VmRecord) -> Option<Pid> {
    let text = fs::read_to_string(pid_file(dirs, rec)).ok()?;
    let raw: i32 = text.trim().parse().ok()?;
    let pid = Pid::from_raw(raw)?;
    test_kill_process(pid).ok()?;
    // Guard against the pid having been reused (e.g. after a reboot).
    let comm = run(&argv!["ps", "-o", "comm=", "-p", raw.to_string()]).ok()?;
    let is_vfkit = Path::new(comm.trim())
        .file_name()
        .is_some_and(|n| n == "vfkit");
    is_vfkit.then_some(pid)
}

pub fn state(dirs: &Dirs, rec: &VmRecord) -> VmState {
    match running_pid(dirs, rec) {
        Some(_) => VmState::Running,
        None => VmState::Stopped,
    }
}

pub fn ip(rec: &VmRecord) -> Result<Option<String>> {
    let Some(mac) = &rec.mac else {
        return Ok(None);
    };
    Ok(fs::read_to_string(dhcp::LEASES)
        .ok()
        .and_then(|leases| dhcp::lookup(&leases, mac)))
}

pub fn start(dirs: &Dirs, rec: &VmRecord) -> Result<()> {
    if let Some(pid) = running_pid(dirs, rec) {
        eprintln!(
            "VM '{}' is already running (pid {})",
            rec.slug,
            pid.as_raw_nonzero()
        );
        return Ok(());
    }
    launch(dirs, rec)
}

pub fn stop(dirs: &Dirs, rec: &VmRecord) -> Result<()> {
    let Some(pid) = running_pid(dirs, rec) else {
        let _ = fs::remove_file(pid_file(dirs, rec));
        eprintln!("VM '{}' is not running", rec.slug);
        return Ok(());
    };
    eprintln!("Stopping VM '{}'...", rec.slug);
    let _ = kill_process(pid, Signal::TERM);
    let deadline = std::time::Instant::now() + STOP_TIMEOUT;
    while test_kill_process(pid).is_ok() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(250));
    }
    if test_kill_process(pid).is_ok() {
        let _ = kill_process(pid, Signal::KILL);
    }
    let _ = fs::remove_file(pid_file(dirs, rec));
    eprintln!("Stopped VM '{}'", rec.slug);
    Ok(())
}
