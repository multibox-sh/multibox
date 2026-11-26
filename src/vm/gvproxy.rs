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

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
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
/// Name of the VM-facing socket in the runtime directory.
const NET_SOCKET: &str = "net.sock";
/// Name of the services (HTTP API) socket in the runtime directory.
const SERVICES_SOCKET: &str = "gvproxy.sock";
const START_TIMEOUT: Duration = Duration::from_secs(10);

pub fn services_socket(runtime: &Path) -> PathBuf {
    runtime.join(SERVICES_SOCKET)
}

/// Start gvproxy with its sockets in `runtime`, and connect to its
/// VM-facing socket. The connection is to be handed to the VM; gvproxy
/// exits when it is closed.
pub fn launch(exe: &Path, runtime: &Path, log: &Path) -> Result<(Child, UnixStream)> {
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
    let args = argv![
        exe,
        "-listen-qemu",
        format!("unix://{}", net.display()),
        "-services",
        format!("unix://{}", services.display()),
        // No host port forwarded to the guest's ssh.
        "-ssh-port",
        "-1",
        "-subnet",
        SUBNET,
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

/// Send a request on the services socket; returns the stream positioned
/// after the response headers, and the status code.
fn request(services: &Path, method: &str, path: &str) -> Result<(BufReader<UnixStream>, u16)> {
    let mut stream = UnixStream::connect(services)
        .with_context(|| format!("Can't connect to {}", services.display()))?;
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    write!(
        stream,
        "{method} {path} HTTP/1.1\r\nHost: gvproxy\r\nConnection: close\r\n\r\n"
    )?;
    let mut reader = BufReader::new(stream);
    let mut status_line = String::new();
    reader.read_line(&mut status_line)?;
    let status = parse_status(&status_line)
        .with_context(|| format!("Bad response from gvproxy: {:?}", status_line.trim()))?;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 || line.trim().is_empty() {
            break;
        }
    }
    Ok((reader, status))
}

fn parse_status(line: &str) -> Option<u16> {
    let mut parts = line.split_whitespace();
    parts.next()?.starts_with("HTTP/").then_some(())?;
    parts.next()?.parse().ok()
}

/// DHCP leases, as IP address → MAC address.
fn leases(services: &Path) -> Result<HashMap<String, String>> {
    let (mut reader, status) = request(services, "GET", "/leases")?;
    let mut body = String::new();
    reader.read_to_string(&mut body)?;
    if status != 200 {
        bail!("gvproxy /leases failed ({status}): {}", body.trim());
    }
    serde_json::from_str(&body).context("Can't parse gvproxy leases")
}

/// The guest address leased to `mac`.
pub fn lease(services: &Path, mac: &str) -> Result<Option<String>> {
    Ok(lookup(&leases(services)?, mac))
}

fn lookup(leases: &HashMap<String, String>, mac: &str) -> Option<String> {
    leases
        .iter()
        .find(|(_, m)| m.eq_ignore_ascii_case(mac))
        .map(|(ip, _)| ip.clone())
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
    fn status() {
        assert_eq!(parse_status("HTTP/1.1 200 OK\r\n"), Some(200));
        assert_eq!(parse_status("HTTP/1.1 404 Not Found\r\n"), Some(404));
        assert_eq!(parse_status("OK"), None);
    }

    #[test]
    fn leases() {
        let leases: HashMap<String, String> = serde_json::from_str(
            r#"{"192.168.200.1":"5a:94:ef:e4:0c:dd","192.168.200.3":"52:54:00:ab:cd:ef"}"#,
        )
        .unwrap();
        assert_eq!(
            lookup(&leases, "52:54:00:AB:CD:EF").as_deref(),
            Some("192.168.200.3")
        );
        assert_eq!(lookup(&leases, "52:54:00:00:00:01"), None);
    }
}
