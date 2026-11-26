//! gvproxy: the userspace network stack every VM's virtio-net connects to.
//!
//! Each VM gets its own gvproxy, so VMs don't share a network. The guest
//! sees an ordinary NAT network with DHCP and DNS at the gateway; gvproxy
//! makes an ordinary host socket for each guest connection. The host can't
//! reach the guest's address directly: connections into the guest go
//! through the `/tunnel` endpoint on gvproxy's services socket.
//!
//! The VM-facing side uses qemu's framing (`-listen-qemu`), which krunkit's
//! `virtio-net,type=unixstream` and qemu's `-netdev stream` both speak.
//! gvproxy exits when that stream closes, so it lives and dies with the VM.
//!
//! The guest always gets [`GUEST_IP`], from a static DHCP lease for its
//! MAC address. So its address is known without asking gvproxy, and stays
//! the same if gvproxy is restarted (a new gvproxy has no leases, and the
//! guest only asks again when its lease runs out).

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::Child;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};

use super::process;
use crate::argv;
use crate::exec::command;

/// The guest network. gvproxy's default, 192.168.127.0/24, contains podman
/// machine's host gateway on macOS.
const SUBNET: &str = "192.168.200.0/24";
/// The guest's address on its network (not reachable from the host).
pub const GUEST_IP: &str = "192.168.200.2";
const CONFIG: &str = "gvproxy.yaml";
/// Name of the VM-facing socket in the runtime directory.
const NET_SOCKET: &str = "net.sock";
/// Name of the services (HTTP API) socket in the runtime directory.
const SERVICES_SOCKET: &str = "gvproxy.sock";
const START_TIMEOUT: Duration = Duration::from_secs(10);

/// Where podman's packages install gvproxy (it is usually not on PATH).
const LOCATIONS: &[&str] = &[
    "/opt/podman/bin/gvproxy", // podman installer (macOS)
    "/opt/homebrew/opt/podman/libexec/podman/gvproxy", // Homebrew
    "/usr/libexec/podman/gvproxy", // Fedora etc.
    "/usr/local/libexec/podman/gvproxy",
];

pub fn exe() -> Result<PathBuf> {
    if let Some(path) = LOCATIONS.iter().map(Path::new).find(|p| p.exists()) {
        return Ok(path.to_path_buf());
    }
    crate::exec::find_exe("gvproxy").context(
        "gvproxy is required; install podman (on macOS, from https://podman.io; it includes gvproxy)",
    )
}

pub fn services_socket(runtime: &Path) -> PathBuf {
    runtime.join(SERVICES_SOCKET)
}

/// gvproxy's configuration. With a configuration file, gvproxy adds no
/// static lease or port forward of its own.
fn config(mac: &str) -> String {
    format!("stack:\n  subnet: {SUBNET}\n  dhcpStaticLeases:\n    {GUEST_IP}: \"{mac}\"\n")
}

/// Start gvproxy with its sockets in `runtime`, for a guest with MAC
/// address `mac`, and connect to its VM-facing socket. The connection is to
/// be handed to the VM; gvproxy exits when it is closed.
pub fn launch(exe: &Path, runtime: &Path, log: &Path, mac: &str) -> Result<(Child, UnixStream)> {
    let net = runtime.join(NET_SOCKET);
    let services = services_socket(runtime);
    for sock in [&net, &services] {
        match std::fs::remove_file(sock) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                return Err(e).with_context(|| format!("Can't remove {}", sock.display()));
            }
            _ => {}
        }
    }
    let config_path = runtime.join(CONFIG);
    std::fs::write(&config_path, config(mac))
        .with_context(|| format!("Can't write {}", config_path.display()))?;
    let args = argv![
        exe,
        "-config",
        &config_path,
        "-listen-qemu",
        format!("unix://{}", net.display()),
        "-services",
        format!("unix://{}", services.display()),
    ];
    let mut child = process::spawn(command(&args), log)?;

    // gvproxy treats the first connection as the VM, so don't probe the
    // socket: the first successful connect is the one we keep.
    let deadline = Instant::now() + START_TIMEOUT;
    loop {
        if let Some(status) = child.try_wait()? {
            bail!("gvproxy exited ({status}); see {}", log.display());
        }
        if net.exists()
            && let Ok(stream) = UnixStream::connect(&net)
        {
            return Ok((child, stream));
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            bail!("gvproxy didn't start; see {}", log.display());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// A stream to `ip:port` in the guest. gvproxy answers a bare `OK` and the
/// connection becomes the stream; it says `OK` even if nothing is
/// listening, in which case the stream just closes.
pub fn tunnel(services: &Path, ip: &str, port: u16) -> Result<UnixStream> {
    let mut stream = UnixStream::connect(services)
        .with_context(|| format!("Can't connect to {}", services.display()))?;
    write!(
        stream,
        "POST /tunnel?ip={ip}&port={port} HTTP/1.1\r\nHost: gvproxy\r\n\r\n"
    )?;
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    let mut reply = [0u8; 2];
    stream
        .read_exact(&mut reply)
        .context("No reply from gvproxy /tunnel")?;
    if &reply != b"OK" {
        let mut rest = vec![];
        let _ = stream.read_to_end(&mut rest);
        bail!(
            "gvproxy /tunnel failed: {}",
            String::from_utf8_lossy(&[&reply[..], &rest].concat()).trim()
        );
    }
    stream.set_read_timeout(None)?;
    Ok(stream)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_yaml() {
        let yaml = config("52:54:00:ab:cd:ef");
        assert!(yaml.contains("subnet: 192.168.200.0/24"));
        assert!(
            yaml.contains("192.168.200.2: \"52:54:00:ab:cd:ef\""),
            "{yaml}"
        );
    }
}
