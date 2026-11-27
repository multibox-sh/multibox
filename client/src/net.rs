//! Networking for the sandbox's VMs: each VM's virtio-net reaches a
//! gvproxy here in the sandbox, so its traffic is subject to the sandbox's
//! network policy (gvproxy has its own entry in the policy).
//!
//! A background network agent (`mbox vm net-agent`, one per sandbox,
//! started by the other commands) watches the daemon for the sandbox's
//! running VMs. For each, it opens a network link to the daemon, starts a
//! gvproxy, and relays frames between them, starting over if either goes
//! away. Both gvproxy and the agent are started with `setsid -f`, so that
//! their only ancestor is the sandbox's init: OpenShell's policy matches a
//! process's ancestors too, and they shouldn't get the endpoints of
//! whatever ran `mbox` (e.g. the agent's inference API).
//!
//! ssh to a VM goes through its gvproxy's `/tunnel` endpoint, without the
//! daemon.

use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, Read, Write};
use std::net::Shutdown;
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};

use crate::protocol::{
    HEARTBEAT, HEARTBEAT_INTERVAL, LINK_TIMEOUT, NetVm, Request, is_heartbeat, read_frame,
    read_line,
};
use crate::{exchange, log};

/// Where the agent keeps its lock, log and gvproxy sockets.
const BASE: &str = "/tmp/mbox-net";
/// Fedora's gvisor-tap-vsock package.
const GVPROXY: &str = "/usr/libexec/podman/gvproxy";
/// The guest network, as on the host (see the host mbox's gvproxy.rs).
const SUBNET: &str = "192.168.200.0/24";
pub const GUEST_IP: &str = "192.168.200.2";
const GVPROXY_START_TIMEOUT: Duration = Duration::from_secs(10);
/// How long ssh-proxy waits for a (possibly just started) VM.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(180);
const READ_BUFFER: usize = 256 * 1024;

/// The base directory, created with mode 0700 and checked.
fn base_dir() -> Result<PathBuf> {
    let dir = PathBuf::from(BASE);
    match fs::DirBuilder::new().mode(0o700).create(&dir) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e).with_context(|| format!("Can't create {BASE}")),
    }
    let meta = fs::symlink_metadata(&dir)?;
    // It's in /tmp, so it must be ours and private. (/proc/self is owned
    // by our uid.)
    let uid = fs::metadata("/proc/self")?.uid();
    if !meta.is_dir() || meta.uid() != uid || meta.mode() & 0o077 != 0 {
        bail!("{BASE} must be a directory owned by you with mode 0700");
    }
    Ok(dir)
}

fn vm_dir(name: &str) -> Result<PathBuf> {
    let dir = base_dir()?.join(name);
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

fn services_socket(name: &str) -> Result<PathBuf> {
    Ok(vm_dir(name)?.join("gvproxy.sock"))
}

/// Start the network agent in the background unless it's running.
pub fn ensure_agent() -> Result<()> {
    let dir = base_dir()?;
    let lock = File::create(dir.join("agent.lock"))?;
    if lock.try_lock().is_err() {
        return Ok(()); // running
    }
    drop(lock);
    let log = OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("agent.log"))?;
    let exe = std::env::current_exe().context("Can't find the mbox executable")?;
    // setsid -f forks, so the agent is reparented to init.
    let status = Command::new("setsid")
        .arg("-f")
        .arg(exe)
        .args(["vm", "net-agent"])
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log)
        .status()
        .context("Can't start the network agent")?;
    if !status.success() {
        bail!("Can't start the network agent (setsid: {status})");
    }
    Ok(())
}

/// `mbox vm net-agent`: run the network agent (in the foreground).
pub fn agent() -> Result<()> {
    let dir = base_dir()?;
    let lock = File::create(dir.join("agent.lock"))?;
    if lock.try_lock().is_err() {
        return Ok(()); // another agent won
    }
    log!("network agent starting (pid {})", std::process::id());
    let mut relays: HashMap<String, JoinHandle<()>> = HashMap::new();
    let mut last_error = None;
    loop {
        let error = watch(&mut relays).err().map(|e| format!("{e:#}"));
        // Report a persistent problem once.
        if let Some(e) = &error
            && error != last_error
        {
            log!("watching VMs: {e}");
        }
        last_error = error;
        std::thread::sleep(Duration::from_secs(2));
    }
}

/// Follow the daemon's list of running VMs, starting a relay for each.
fn watch(relays: &mut HashMap<String, JoinHandle<()>>) -> Result<()> {
    let (_, mut reader) = exchange(Request::Watch, false)?;
    let stream = reader.get_ref().try_clone()?;
    stream.set_read_timeout(Some(LINK_TIMEOUT))?;
    let alive = stream.try_clone()?;
    std::thread::spawn(move || {
        let mut alive = alive;
        while alive.write_all(b"null\n").is_ok() {
            std::thread::sleep(HEARTBEAT_INTERVAL);
        }
    });
    let result = (|| loop {
        let vms: Vec<NetVm> = read_line(&mut reader)?.ok_or_else(|| anyhow!("closed"))?;
        relays.retain(|_, relay| !relay.is_finished());
        for vm in vms {
            if !relays.contains_key(&vm.slug) {
                let name = vm.slug.clone();
                relays.insert(name, std::thread::spawn(move || relay(vm)));
            }
        }
    })();
    let _ = stream.shutdown(Shutdown::Both);
    result
}

/// Keep VM `vm` networked until it stops (the daemon then refuses the
/// link), or the daemon can't be reached (the watch restarts us).
fn relay(vm: NetVm) {
    log!("{}: networking", vm.slug);
    loop {
        match session(&vm) {
            Ok(why) => log!("{}: network link ended ({why})", vm.slug),
            Err(e) => {
                log!("{}: stopped networking: {e:#}", vm.slug);
                return;
            }
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}

fn gvproxy_config(mac: &str) -> String {
    format!("stack:\n  subnet: {SUBNET}\n  dhcpStaticLeases:\n    {GUEST_IP}: \"{mac}\"\n")
}

/// Start a gvproxy for `vm` and connect to its VM-facing socket.
fn launch_gvproxy(vm: &NetVm) -> Result<UnixStream> {
    let dir = vm_dir(&vm.slug)?;
    let net = dir.join("net.sock");
    let services = dir.join("gvproxy.sock");
    for sock in [&net, &services] {
        match fs::remove_file(sock) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
    }
    let config = dir.join("gvproxy.yaml");
    fs::write(&config, gvproxy_config(&vm.mac))?;
    let log = OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("gvproxy.log"))?;
    let status = Command::new("setsid")
        .arg("-f")
        .arg(GVPROXY)
        .arg("-config")
        .arg(&config)
        .arg("-listen-qemu")
        .arg(format!("unix://{}", net.display()))
        .arg("-services")
        .arg(format!("unix://{}", services.display()))
        // Nothing gvproxy needs, and not the daemon token.
        .env_clear()
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log)
        .status()
        .context("Can't start gvproxy")?;
    if !status.success() {
        bail!("Can't start gvproxy (setsid: {status})");
    }
    // gvproxy treats the first connection as the VM: don't probe, keep
    // the first one that works. It exits when this connection closes.
    let deadline = Instant::now() + GVPROXY_START_TIMEOUT;
    loop {
        if net.exists()
            && let Ok(stream) = UnixStream::connect(&net)
        {
            return Ok(stream);
        }
        if Instant::now() >= deadline {
            bail!(
                "gvproxy didn't start; see {}",
                dir.join("gvproxy.log").display()
            );
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// One network link: Err if there's no point trying again, else why it
/// ended.
fn session(vm: &NetVm) -> Result<String> {
    // Connect to the daemon first: a gvproxy whose stream never connects
    // would just linger.
    let (_, from_daemon) = exchange(
        Request::Network {
            slug: vm.slug.clone(),
        },
        false,
    )?;
    let daemon = from_daemon.get_ref().try_clone()?;
    let gvproxy = match launch_gvproxy(vm) {
        Ok(gvproxy) => gvproxy,
        Err(e) => {
            let _ = daemon.shutdown(Shutdown::Both);
            return Ok(format!("{e:#}"));
        }
    };
    daemon.set_read_timeout(Some(LINK_TIMEOUT))?;
    daemon.set_write_timeout(Some(LINK_TIMEOUT))?;
    let to_daemon = Arc::new(Mutex::new(daemon.try_clone()?));

    let shutdown = {
        let daemon = Arc::new(daemon.try_clone()?);
        let gvproxy = Arc::new(gvproxy.try_clone()?);
        move || {
            let _ = daemon.shutdown(Shutdown::Both);
            let _ = gvproxy.shutdown(Shutdown::Both);
        }
    };

    // gvproxy -> daemon
    let up = {
        let to_daemon = to_daemon.clone();
        let mut from_gvproxy = BufReader::with_capacity(READ_BUFFER, gvproxy.try_clone()?);
        let shutdown = shutdown.clone();
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let why = loop {
                match read_frame(&mut from_gvproxy, &mut buf) {
                    Ok(true) => {
                        if let Err(e) = to_daemon.lock().unwrap().write_all(&buf) {
                            break format!("writing to the daemon: {e}");
                        }
                    }
                    Ok(false) => break "gvproxy closed".into(),
                    Err(e) => break format!("reading from gvproxy: {e}"),
                }
            };
            shutdown();
            why
        })
    };
    // heartbeats -> daemon
    {
        let to_daemon = to_daemon.clone();
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(HEARTBEAT_INTERVAL);
                if to_daemon.lock().unwrap().write_all(&HEARTBEAT).is_err() {
                    break;
                }
            }
        });
    }
    // daemon -> gvproxy
    let mut from_daemon = BufReader::with_capacity(READ_BUFFER, from_daemon.into_inner());
    let mut to_gvproxy = gvproxy;
    let mut buf = Vec::new();
    let down = loop {
        match read_frame(&mut from_daemon, &mut buf) {
            Ok(true) if is_heartbeat(&buf) => {}
            Ok(true) => {
                if let Err(e) = to_gvproxy.write_all(&buf) {
                    break format!("writing to gvproxy: {e}");
                }
            }
            Ok(false) => break "the daemon closed it".into(),
            Err(e) => break format!("reading from the daemon: {e}"),
        }
    };
    shutdown();
    let up = up.join().unwrap_or_default();
    Ok(format!("{down}; {up}"))
}

/// A stream to `port` on the VM through its gvproxy. gvproxy answers a
/// bare `OK` and the connection becomes the stream, even if nothing is
/// listening (then it just closes).
fn tunnel(services: &Path, port: u16) -> Result<UnixStream> {
    let mut stream = UnixStream::connect(services)?;
    write!(
        stream,
        "POST /tunnel?ip={GUEST_IP}&port={port} HTTP/1.1\r\nHost: gvproxy\r\n\r\n"
    )?;
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    let mut reply = [0u8; 2];
    stream.read_exact(&mut reply)?;
    if &reply != b"OK" {
        bail!("gvproxy /tunnel failed");
    }
    Ok(stream)
}

/// A stream to `port` on VM `name`, with the first bytes the VM sent
/// (sshd speaks first; until it does, the VM isn't ready).
pub fn connect(name: &str, port: u16) -> Result<(UnixStream, Vec<u8>)> {
    let services = services_socket(name)?;
    let start = Instant::now();
    let mut said = false;
    let mut last_error = String::from("no network yet");
    while start.elapsed() < CONNECT_TIMEOUT {
        // ssh shows this; otherwise a booting VM looks like a hang.
        if !said && start.elapsed() > Duration::from_secs(5) {
            eprintln!("Waiting for VM '{name}' to accept connections...");
            said = true;
        }
        match tunnel(&services, port) {
            Ok(mut stream) => {
                let mut buf = vec![0u8; 4096];
                match stream.read(&mut buf) {
                    Ok(n) if n > 0 => {
                        buf.truncate(n);
                        stream.set_read_timeout(None)?;
                        return Ok((stream, buf));
                    }
                    Ok(_) => last_error = format!("{GUEST_IP}:{port}: connection closed"),
                    Err(e) => last_error = format!("{GUEST_IP}:{port}: {e}"),
                }
            }
            Err(e) => last_error = format!("{e:#}"),
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    bail!("Can't connect to VM '{name}': {last_error}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config() {
        let yaml = gvproxy_config("52:54:00:ab:cd:ef");
        assert!(yaml.contains("subnet: 192.168.200.0/24"));
        assert!(yaml.contains("192.168.200.2: \"52:54:00:ab:cd:ef\""));
    }
}
