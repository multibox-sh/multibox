//! macOS backend: krunkit (libkrun on Hypervisor.framework), with a
//! gvproxy per VM for networking.
//!
//! krunkit and gvproxy run detached in the background; their pids and
//! krunkit's REST port are kept in `running.json` in the VM directory.
//! The krunkit and gvproxy that come with the podman installer (in
//! `/opt/podman/bin`) are used.

use std::fs;
use std::io::{Read, Write};
use std::mem::ManuallyDrop;
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::os::fd::{AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use rustix::process::Signal;
use serde::{Deserialize, Serialize};

use super::{ISO, VmRecord, VmState, cloudinit, gvproxy, process};
use crate::argv;
use crate::exec::{command, find_exe, run};
use crate::paths::{Dirs, read_json, write_json};

const DISK: &str = "disk.raw";
const RUNNING: &str = "running.json";
const KRUNKIT_LOG: &str = "krunkit.log";
const GVPROXY_LOG: &str = "gvproxy.log";
const SERIAL_LOG: &str = "serial.log";
const PODMAN_BIN: &str = "/opt/podman/bin";
/// The fd krunkit gets its network connection on.
const NET_FD: i32 = 3;
/// How long to wait for an orderly guest shutdown.
const STOP_TIMEOUT: Duration = Duration::from_secs(30);

/// The processes behind a running VM.
#[derive(Debug, Serialize, Deserialize)]
struct Running {
    krunkit_pid: u32,
    gvproxy_pid: u32,
    rest_port: u16,
}

/// A program from the podman installer, else from PATH.
fn podman_exe(name: &str) -> Result<PathBuf> {
    let path = Path::new(PODMAN_BIN).join(name);
    if path.exists() {
        return Ok(path);
    }
    find_exe(name).with_context(|| {
        format!("{name} is required; install podman from https://podman.io (it includes {name})")
    })
}

pub fn check_prerequisites() -> Result<()> {
    podman_exe("krunkit")?;
    podman_exe("gvproxy")?;
    find_exe("hdiutil")?;
    if !cfg!(target_arch = "aarch64") {
        bail!("krunkit requires Apple silicon");
    }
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

pub fn create(dirs: &Dirs, rec: &VmRecord, base: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let disk = rec.dir(dirs).join(DISK);
    eprintln!("Creating disk...");
    // std::fs::copy makes an APFS clone when possible. Disks are raw:
    // libkrun's qcow2 support doesn't survive krunkit being killed.
    fs::copy(base, &disk).with_context(|| format!("Can't copy {}", base.display()))?;
    fs::set_permissions(&disk, fs::Permissions::from_mode(0o644))?;
    launch(dirs, rec)
}

/// Whether the guest has finished its first boot: cloud-init writes a
/// marker to the console when it's done, and the result is remembered in
/// the record.
fn provisioned(dirs: &Dirs, rec: &VmRecord) -> Result<bool> {
    if rec.provisioned {
        return Ok(true);
    }
    let log = fs::read(rec.dir(dirs).join(SERIAL_LOG)).unwrap_or_default();
    let marker = cloudinit::DONE_MARKER.as_bytes();
    if !log.windows(marker.len()).any(|w| w == marker) {
        return Ok(false);
    }
    let mut rec = rec.clone();
    rec.provisioned = true;
    super::write_record(dirs, &rec)?;
    Ok(true)
}

/// A free port on localhost for krunkit's REST API. (krunkit only takes
/// a TCP address for it.)
fn free_port() -> Result<u16> {
    Ok(TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?
        .local_addr()?
        .port())
}

fn launch(dirs: &Dirs, rec: &VmRecord) -> Result<()> {
    let dir = rec.dir(dirs);
    let runtime = dirs.vm_runtime(&rec.slug)?;
    let mac = rec.mac.as_deref().context("VM record has no MAC address")?;
    let path = |name: &str| dir.join(name).display().to_string();

    // The cloud-init ISO carries the RHEL activation key, so it is only
    // attached until the first boot is done.
    let attach_iso = !provisioned(dirs, rec)?;

    let (mut gvproxy, net) =
        gvproxy::launch(&podman_exe("gvproxy")?, &runtime, &dir.join(GVPROXY_LOG))?;

    let rest_port = free_port()?;
    let mut args = argv![
        podman_exe("krunkit")?,
        "--cpus",
        "2",
        "--memory",
        "4096",
        "--restful-uri",
        format!("tcp://localhost:{rest_port}"),
        "--device",
        format!("virtio-blk,path={},format=raw", path(DISK)),
    ];
    if attach_iso {
        args.extend(argv![
            "--device",
            format!("virtio-blk,path={},format=raw", path(ISO))
        ]);
    }
    args.extend(argv![
        "--device",
        format!("virtio-net,type=unixstream,fd={NET_FD},mac={mac}"),
        "--device",
        "virtio-rng",
        // The guest's hvc0.
        "--device",
        format!("virtio-serial,logFilePath={}", path(SERIAL_LOG)),
    ]);
    let mut cmd = command(&args);
    pass_fd(&mut cmd, &net);
    let log_path = dir.join(KRUNKIT_LOG);
    let mut krunkit = match process::spawn(cmd, &log_path) {
        Ok(child) => child,
        Err(e) => {
            let _ = gvproxy.kill();
            return Err(e);
        }
    };
    // krunkit has its own copy now; gvproxy exits when krunkit's closes.
    drop(net);

    write_json(
        &dir.join(RUNNING),
        &Running {
            krunkit_pid: krunkit.id(),
            gvproxy_pid: gvproxy.id(),
            rest_port,
        },
    )?;

    std::thread::sleep(Duration::from_secs(1));
    if let Some(status) = krunkit.try_wait()? {
        let _ = gvproxy.kill();
        let _ = gvproxy.wait();
        let _ = fs::remove_file(dir.join(RUNNING));
        bail!("krunkit exited ({status}); see {}", log_path.display());
    }
    eprintln!("Started VM '{}' (krunkit pid {})", rec.slug, krunkit.id());
    Ok(())
}

/// Make `stream` the child's fd [`NET_FD`].
fn pass_fd(cmd: &mut std::process::Command, stream: &UnixStream) {
    let raw = stream.as_raw_fd();
    // SAFETY: the closure runs between fork and exec, and only makes
    // async-signal-safe calls (fcntl, dup2) on fds that are open there.
    unsafe {
        cmd.pre_exec(move || {
            let fd = BorrowedFd::borrow_raw(raw);
            if raw == NET_FD {
                // dup2 onto itself would leave close-on-exec set.
                let flags = rustix::io::fcntl_getfd(fd)?;
                rustix::io::fcntl_setfd(fd, flags - rustix::io::FdFlags::CLOEXEC)?;
            } else {
                // dup2 clears close-on-exec on the new fd.
                let mut target = ManuallyDrop::new(OwnedFd::from_raw_fd(NET_FD));
                rustix::io::dup2(fd, &mut target)?;
            }
            Ok(())
        });
    }
}

fn running(dirs: &Dirs, rec: &VmRecord) -> Option<Running> {
    read_json(&rec.dir(dirs).join(RUNNING)).ok().flatten()
}

/// The running VM's processes, if krunkit is running.
fn live(dirs: &Dirs, rec: &VmRecord) -> Option<Running> {
    running(dirs, rec).filter(|r| process::check(r.krunkit_pid, "krunkit").is_some())
}

pub fn state(dirs: &Dirs, rec: &VmRecord) -> VmState {
    match live(dirs, rec) {
        Some(_) => VmState::Running,
        None => VmState::Stopped,
    }
}

fn services_socket(dirs: &Dirs, rec: &VmRecord) -> PathBuf {
    gvproxy::services_socket(&dirs.runtime.join("vms").join(&rec.slug))
}

/// The guest's address on its gvproxy network (not reachable from the host).
pub fn ip(dirs: &Dirs, rec: &VmRecord) -> Result<Option<String>> {
    let (Some(mac), Some(_)) = (&rec.mac, live(dirs, rec)) else {
        return Ok(None);
    };
    // gvproxy may not be answering yet (or have died); there's no address
    // then either.
    Ok(gvproxy::lease(&services_socket(dirs, rec), mac)
        .ok()
        .flatten())
}

/// A stream to `port` in the guest, through gvproxy. Ok(Err) for errors
/// that are expected while the VM is booting.
pub fn connect(
    dirs: &Dirs,
    rec: &VmRecord,
    port: u16,
) -> Result<std::result::Result<UnixStream, String>> {
    let Some(ip) = ip(dirs, rec)? else {
        return Ok(Err("no IP address yet".into()));
    };
    let stream = gvproxy::tunnel(&services_socket(dirs, rec), &ip, port)?;
    // gvproxy says OK whether or not the guest accepted the connection;
    // the servers we connect to (sshd) speak first, so wait for that.
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    let mut buf = [0u8; 1];
    let peeked = rustix::net::recv(&stream, &mut buf, rustix::net::RecvFlags::PEEK);
    stream.set_read_timeout(None)?;
    match peeked {
        Ok((0, _)) => Ok(Err(format!("{ip}:{port}: connection closed"))),
        Ok(_) => Ok(Ok(stream)),
        Err(e) => Ok(Err(format!("{ip}:{port}: {e}"))),
    }
}

pub fn start(dirs: &Dirs, rec: &VmRecord) -> Result<()> {
    if let Some(r) = live(dirs, rec) {
        eprintln!(
            "VM '{}' is already running (krunkit pid {})",
            rec.slug, r.krunkit_pid
        );
        return Ok(());
    }
    cleanup(dirs, rec);
    launch(dirs, rec)
}

/// Ask krunkit for an orderly shutdown: the guest sees a restart key
/// press, which logind handles by shutting down (krunkit exits on both
/// reboot and poweroff).
fn request_stop(port: u16) -> Result<()> {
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

pub fn stop(dirs: &Dirs, rec: &VmRecord) -> Result<()> {
    let Some(r) = live(dirs, rec) else {
        cleanup(dirs, rec);
        eprintln!("VM '{}' is not running", rec.slug);
        return Ok(());
    };
    eprintln!("Stopping VM '{}'...", rec.slug);
    if let Some(pid) = process::check(r.krunkit_pid, "krunkit") {
        // SIGTERM is a hard kill for krunkit, so it's REST Stop, then
        // SIGKILL if the guest doesn't shut down.
        let stopped = request_stop(r.rest_port).is_ok() && process::wait_exit(pid, STOP_TIMEOUT);
        if !stopped {
            eprintln!("VM '{}' didn't shut down; killing it", rec.slug);
            process::kill(pid);
        }
    }
    cleanup(dirs, rec);
    eprintln!("Stopped VM '{}'", rec.slug);
    Ok(())
}

/// Clean up after a VM that isn't running: stop a leftover gvproxy (it
/// normally exits with krunkit) and remove the run state and sockets.
fn cleanup(dirs: &Dirs, rec: &VmRecord) {
    if let Some(r) = running(dirs, rec)
        && let Some(pid) = process::check(r.gvproxy_pid, "gvproxy")
        && !process::wait_exit(pid, Duration::from_secs(2))
    {
        process::terminate(pid, Signal::TERM, Duration::from_secs(5));
    }
    let _ = fs::remove_file(rec.dir(dirs).join(RUNNING));
    let _ = fs::remove_dir_all(dirs.runtime.join("vms").join(&rec.slug));
}
