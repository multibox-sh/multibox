//! The krunkit backend (libkrun on Hypervisor.framework; macOS only), the
//! default on macOS. Uses the krunkit that comes with the podman installer
//! (in `/opt/podman/bin`).
//!
//! What's specific to krunkit: raw disks (APFS clones), the REST API for
//! shutdown, and that a reboot inside the guest stops krunkit.

use std::fs;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};

use super::machine::{NET_FD, SERIAL_LOG, Spec, Stopper, VmCommand};
use super::{ISO, MEMORY_MIB, VmRecord};
use crate::argv;
use crate::exec::{find_exe, run};
use crate::paths::Dirs;

const DISK: &str = "disk.raw";
const PODMAN_BIN: &str = "/opt/podman/bin";

/// krunkit, preferably the podman installer's.
fn exe() -> Result<PathBuf> {
    let path = Path::new(PODMAN_BIN).join("krunkit");
    if path.exists() {
        return Ok(path);
    }
    find_exe("krunkit")
        .context("krunkit is required; install podman from https://podman.io (it includes krunkit)")
}

pub fn check_prerequisites() -> Result<()> {
    if !cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        bail!("krunkit is only supported on macOS with Apple silicon");
    }
    exe()?;
    let version = run(&argv!["sw_vers", "-productVersion"])?;
    let major: u32 = version
        .trim()
        .split('.')
        .next()
        .and_then(|m| m.parse().ok())
        .unwrap_or(0);
    if major < 14 {
        bail!(
            "krunkit requires macOS 14 or later (this is {})",
            version.trim()
        );
    }
    Ok(())
}

/// Create the VM's disk from the raw image `base`.
pub fn create_disk(dirs: &Dirs, rec: &VmRecord, base: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let disk = rec.dir(dirs).join(DISK);
    // std::fs::copy makes an APFS clone when possible. Disks are raw:
    // libkrun's qcow2 support doesn't survive krunkit being killed.
    fs::copy(base, &disk).with_context(|| format!("Can't copy {}", base.display()))?;
    fs::set_permissions(&disk, fs::Permissions::from_mode(0o644))?;
    Ok(())
}

/// A free port on localhost for krunkit's REST API. (krunkit only takes
/// a TCP address for it.)
fn free_port() -> Result<u16> {
    Ok(TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?
        .local_addr()?
        .port())
}

pub fn command(spec: &Spec) -> Result<VmCommand> {
    let rest_port = free_port()?;
    // krunkit always boots with its bundled EFI firmware.
    let mut args = argv![
        exe()?,
        "--cpus",
        "2",
        "--memory",
        MEMORY_MIB.to_string(),
        "--restful-uri",
        format!("tcp://localhost:{rest_port}"),
        "--device",
        format!("virtio-blk,path={},format=raw", spec.path(DISK)),
    ];
    if spec.attach_iso {
        args.extend(argv![
            "--device",
            format!("virtio-blk,path={},format=raw", spec.path(ISO))
        ]);
    }
    args.extend(argv![
        "--device",
        format!("virtio-net,type=unixstream,fd={NET_FD},mac={}", spec.mac),
        "--device",
        "virtio-rng",
        // The guest's hvc0.
        "--device",
        format!("virtio-serial,logFilePath={}", spec.path(SERIAL_LOG)),
    ]);
    Ok(VmCommand {
        args,
        stopper: Stopper::Krunkit { rest_port },
    })
}

/// Ask krunkit for an orderly shutdown: the guest sees a restart key
/// press, which logind handles by shutting down (krunkit exits on both
/// reboot and poweroff).
pub fn request_stop(port: u16) -> Result<()> {
    let body = r#"{"state":"Stop"}"#;
    let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port))?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    // One write: krunkit's server may not wait for a body sent separately.
    let request = format!(
        "POST /vm/state HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes())?;
    let mut reply = String::new();
    let _ = stream.read_to_string(&mut reply);
    Ok(())
}
