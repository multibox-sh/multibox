//! Running a VM process: the parts shared by the hypervisor backends
//! ([`super::krunkit`], [`super::qemu`]).
//!
//! Every VM is the same shape: a hypervisor process whose virtio-net is
//! one end of a socketpair (fd [`NET_FD`], qemu's stream framing), the
//! other end relayed by the daemon to the VM's gvproxy (on the host, or
//! for a sandbox's VM, in the sandbox); a virtio console
//! (the guest's `hvc0`) logged to `serial.log`; and a backend-specific way
//! to ask the guest to shut down ([`Stopper`]). The backends only differ in
//! the command line, the disk format, and the [`Stopper`].
//!
//! While the VM runs, its pid and [`Stopper`] are kept in `running.json` in
//! the VM directory, so that a daemon started after a crash can stop VMs
//! left behind (neither krunkit nor qemu exits when its network peer goes
//! away).

use std::fs;
use std::mem::ManuallyDrop;
use std::os::fd::{AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Child;
use std::thread::JoinHandle;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use super::netrelay::{self, Gvproxy, Link};
use super::{VmRecord, attach, cloudinit, gvproxy, krunkit, process, qemu};
use crate::daemon::log;
use crate::exec::{Argv, command};
use crate::paths::{Dirs, read_json, write_json};
use std::sync::Arc;

/// The fd the hypervisor gets its network connection on.
pub const NET_FD: i32 = 3;
/// How long to wait for an orderly guest shutdown.
pub const STOP_TIMEOUT: Duration = Duration::from_secs(30);
/// The guest's virtio console (`hvc0`).
pub const SERIAL_LOG: &str = "serial.log";
const RUNNING: &str = "running.json";
const GVPROXY_LOG: &str = "gvproxy.log";

/// How to ask a running VM's guest to shut down.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Stopper {
    /// krunkit's REST API on localhost.
    Krunkit { rest_port: u16 },
    /// qemu's QMP socket.
    Qemu { qmp: PathBuf },
}

impl Stopper {
    pub fn request_stop(&self) -> Result<()> {
        match self {
            Stopper::Krunkit { rest_port } => krunkit::request_stop(*rest_port),
            Stopper::Qemu { qmp } => qemu::request_stop(qmp),
        }
    }
}

/// What a backend is given to build its command line.
pub struct Spec<'a> {
    /// The VM directory (disk, ISO, logs).
    pub dir: &'a Path,
    /// The VM's runtime directory, for sockets.
    pub runtime: &'a Path,
    pub mac: &'a str,
    /// Attach the cloud-init ISO.
    pub attach_iso: bool,
    pub memory_mib: u64,
    pub cpus: u32,
    /// Enable nested virtualization (krunkit only).
    pub nested: bool,
    /// Experimental: attached images.
    pub attached: Vec<attach::Disk>,
}

impl Spec<'_> {
    /// A file in the VM directory, as a string for the command line.
    pub fn path(&self, name: &str) -> String {
        self.dir.join(name).display().to_string()
    }
}

/// A backend's command line for a VM: network on [`NET_FD`], console to
/// [`SERIAL_LOG`].
pub struct VmCommand {
    pub args: Argv,
    pub stopper: Stopper,
}

/// Written while the VM runs, for finding it after a daemon crash.
#[derive(Debug, Serialize, Deserialize)]
struct Running {
    pid: u32,
    stopper: Stopper,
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

/// A started VM: the hypervisor child and the thread relaying its
/// network, which finishes after the child exits.
pub struct Launched {
    pub child: Child,
    pub relay: JoinHandle<()>,
    pub stopper: Stopper,
    /// For a sandbox's VM, where the sandbox's network connection goes.
    pub link: Option<Arc<Link>>,
}

/// Start the VM. A sandbox's VM is networked through `link`, which should
/// already be connected to the sandbox.
pub fn launch(dirs: &Dirs, rec: &VmRecord, link: Option<Arc<Link>>) -> Result<Launched> {
    let dir = rec.dir(dirs);
    let runtime = dirs.vm_runtime(&rec.slug)?;
    let mac = rec.mac.as_deref().context("VM record has no MAC address")?;
    let backend = rec.backend;

    let vm_command = backend.command(&Spec {
        dir: &dir,
        runtime: &runtime,
        mac,
        // The cloud-init ISO carries the RHEL activation key, so it is only
        // attached until the first boot is done.
        attach_iso: !provisioned(dirs, rec)?,
        memory_mib: rec.memory_mib,
        cpus: rec.cpus,
        nested: rec.nested,
        attached: attach::disks(dirs, rec),
    })?;

    // A host VM gets a gvproxy here; a sandbox's VM uses one in the sandbox.
    let host_gvproxy = match rec.owner {
        None => {
            let gvproxy = Gvproxy {
                exe: gvproxy::exe()?,
                runtime: runtime.clone(),
                log: dir.join(GVPROXY_LOG),
                mac: mac.to_string(),
            };
            let (child, net) = gvproxy.launch()?;
            Some((gvproxy, child, net))
        }
        Some(_) => None,
    };
    let (vm_net, child_net) = UnixStream::pair()?;

    let mut cmd = command(&vm_command.args);
    pass_fd(&mut cmd, &child_net);
    let log_path = dir.join(backend.log_name());
    let mut child = match process::spawn(cmd, &log_path) {
        Ok(child) => child,
        Err(e) => {
            if let Some((_, mut child, _)) = host_gvproxy {
                let _ = child.kill();
                let _ = child.wait();
            }
            return Err(e);
        }
    };
    // Only the child may hold its end, so that the relay sees it close.
    drop(child_net);

    write_json(
        &dir.join(RUNNING),
        &Running {
            pid: child.id(),
            stopper: vm_command.stopper.clone(),
        },
    )?;
    let (relay, link) = match host_gvproxy {
        Some((gvproxy, gvproxy_child, net)) => (
            netrelay::start(rec.slug.clone(), vm_net, gvproxy, gvproxy_child, net)?,
            None,
        ),
        None => {
            let link = link.context("No network link for a sandbox's VM")?;
            let relay = netrelay::start_attached(rec.slug.clone(), vm_net, link.clone())?;
            (relay, Some(link))
        }
    };

    std::thread::sleep(Duration::from_secs(1));
    if let Some(status) = child.try_wait()? {
        let _ = relay.join();
        clear_running(dirs, rec);
        bail!("{backend} exited ({status}); see {}", log_path.display());
    }
    Ok(Launched {
        child,
        relay,
        stopper: vm_command.stopper,
        link,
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

/// Forget the running VM (after it exited).
pub fn clear_running(dirs: &Dirs, rec: &VmRecord) {
    let _ = fs::remove_file(rec.dir(dirs).join(RUNNING));
}

/// Stop a VM process left running by an earlier daemon. Its network is
/// dead, but the [`Stopper`] still works.
pub fn stop_orphan(dirs: &Dirs, rec: &VmRecord) {
    let path = rec.dir(dirs).join(RUNNING);
    let Ok(Some(r)) = read_json::<Running>(&path) else {
        return;
    };
    if let Some(pid) = process::check(r.pid, rec.backend.process_name()) {
        log!(
            "{}: stopping {} left from an earlier daemon (pid {})",
            rec.slug,
            rec.backend,
            r.pid
        );
        let stopped = r.stopper.request_stop().is_ok() && process::wait_exit(pid, STOP_TIMEOUT);
        if !stopped {
            log!("{}: didn't shut down; killing it", rec.slug);
            process::kill(pid);
        }
    }
    clear_running(dirs, rec);
}

/// A stream to `port` in the guest, through gvproxy. Ok(Err) for errors
/// that are expected while the VM is booting.
pub fn connect(
    dirs: &Dirs,
    rec: &VmRecord,
    port: u16,
) -> Result<std::result::Result<UnixStream, String>> {
    let ip = gvproxy::GUEST_IP;
    let services = gvproxy::services_socket(&dirs.runtime.join("vms").join(&rec.slug));
    let stream = match gvproxy::tunnel(&services, ip, port) {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn running_json() {
        let r = Running {
            pid: 7,
            stopper: Stopper::Qemu {
                qmp: "/tmp/q.sock".into(),
            },
        };
        let text = serde_json::to_string(&r).unwrap();
        assert!(text.contains(r#""kind":"qemu""#), "{text}");
        let back: Running = serde_json::from_str(&text).unwrap();
        assert_eq!(back.stopper, r.stopper);
    }
}
