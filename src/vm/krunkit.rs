//! macOS backend: krunkit (libkrun on Hypervisor.framework).
//!
//! The daemon runs krunkit as its child. krunkit's network is one end of a
//! socketpair whose other end the daemon relays to gvproxy (see
//! [`super::netrelay`]). The pid and REST port are also written to
//! `running.json` in the VM directory, so that a daemon started after a
//! crash can find and stop krunkits left behind (krunkit doesn't exit when
//! its network peer goes away).
//!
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
use std::process::Child;
use std::thread::JoinHandle;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use super::netrelay::{self, Gvproxy};
use super::{ISO, VmRecord, cloudinit, gvproxy, process};
use crate::argv;
use crate::daemon::log;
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
pub const STOP_TIMEOUT: Duration = Duration::from_secs(30);

/// Written while krunkit runs, for finding it after a daemon crash.
#[derive(Debug, Serialize, Deserialize)]
struct Running {
    krunkit_pid: u32,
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
    if !cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        bail!("VMs are currently only supported on macOS with Apple silicon");
    }
    podman_exe("krunkit")?;
    podman_exe("gvproxy")?;
    find_exe("hdiutil")?;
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

/// A started VM: the krunkit child and the thread relaying its network,
/// which finishes after krunkit exits.
pub struct Launched {
    pub child: Child,
    pub relay: JoinHandle<()>,
    pub rest_port: u16,
}

pub fn launch(dirs: &Dirs, rec: &VmRecord) -> Result<Launched> {
    let dir = rec.dir(dirs);
    let mac = rec.mac.as_deref().context("VM record has no MAC address")?;
    let path = |name: &str| dir.join(name).display().to_string();

    // The cloud-init ISO carries the RHEL activation key, so it is only
    // attached until the first boot is done.
    let attach_iso = !provisioned(dirs, rec)?;

    let gvproxy = Gvproxy {
        exe: podman_exe("gvproxy")?,
        runtime: dirs.vm_runtime(&rec.slug)?,
        log: dir.join(GVPROXY_LOG),
        mac: mac.to_string(),
    };
    let (mut gvproxy_child, net) = gvproxy.launch()?;
    let (vm_net, krunkit_net) = UnixStream::pair()?;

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
    pass_fd(&mut cmd, &krunkit_net);
    let log_path = dir.join(KRUNKIT_LOG);
    let mut child = match process::spawn(cmd, &log_path) {
        Ok(child) => child,
        Err(e) => {
            let _ = gvproxy_child.kill();
            let _ = gvproxy_child.wait();
            return Err(e);
        }
    };
    // Only krunkit may hold its end, so that the relay sees it close.
    drop(krunkit_net);

    write_json(
        &dir.join(RUNNING),
        &Running {
            krunkit_pid: child.id(),
            rest_port,
        },
    )?;
    let relay = netrelay::start(rec.slug.clone(), vm_net, gvproxy, gvproxy_child, net)?;

    std::thread::sleep(Duration::from_secs(1));
    if let Some(status) = child.try_wait()? {
        let _ = relay.join();
        clear_running(dirs, rec);
        bail!("krunkit exited ({status}); see {}", log_path.display());
    }
    Ok(Launched {
        child,
        relay,
        rest_port,
    })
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

/// Forget the running krunkit (after it exited).
pub fn clear_running(dirs: &Dirs, rec: &VmRecord) {
    let _ = fs::remove_file(rec.dir(dirs).join(RUNNING));
}

/// Stop a krunkit left running by an earlier daemon. Its network is dead,
/// but REST Stop still works.
pub fn stop_orphan(dirs: &Dirs, rec: &VmRecord) {
    let path = rec.dir(dirs).join(RUNNING);
    let Ok(Some(r)) = read_json::<Running>(&path) else {
        return;
    };
    if let Some(pid) = process::check(r.krunkit_pid, "krunkit") {
        log!(
            "{}: stopping krunkit left from an earlier daemon (pid {})",
            rec.slug,
            r.krunkit_pid
        );
        let stopped = request_stop(r.rest_port).is_ok() && process::wait_exit(pid, STOP_TIMEOUT);
        if !stopped {
            log!("{}: didn't shut down; killing it", rec.slug);
            process::kill(pid);
        }
    }
    clear_running(dirs, rec);
}

fn services_socket(dirs: &Dirs, rec: &VmRecord) -> PathBuf {
    gvproxy::services_socket(&dirs.runtime.join("vms").join(&rec.slug))
}

/// A stream to `port` in the guest, through gvproxy. Ok(Err) for errors
/// that are expected while the VM is booting.
pub fn connect(
    dirs: &Dirs,
    rec: &VmRecord,
    port: u16,
) -> Result<std::result::Result<UnixStream, String>> {
    let ip = gvproxy::GUEST_IP;
    let stream = match gvproxy::tunnel(&services_socket(dirs, rec), ip, port) {
        Ok(stream) => stream,
        Err(e) => return Ok(Err(format!("{e:#}"))),
    };
    // gvproxy says OK whether or not the guest accepted the connection;
    // the servers we connect to (sshd) speak first, so wait for that.
    // (On macOS, setting a timeout fails with EINVAL once the other end
    // has closed, so those errors mean "not yet" too.)
    let peeked = stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .and_then(|()| {
            let mut buf = [0u8; 1];
            Ok(rustix::net::recv(&stream, &mut buf, rustix::net::RecvFlags::PEEK)?.0)
        })
        .and_then(|n| stream.set_read_timeout(None).map(|()| n));
    match peeked {
        Ok(0) => Ok(Err(format!("{ip}:{port}: connection closed"))),
        Ok(_) => Ok(Ok(stream)),
        Err(e) => Ok(Err(format!("{ip}:{port}: {e}"))),
    }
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
