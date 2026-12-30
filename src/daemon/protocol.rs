//! The daemon protocol.
//!
//! A client connects to the daemon's socket and sends one request as a
//! line of JSON. The daemon answers with any number of [`Reply::Message`]
//! lines (progress, for the user), [`Reply::Keepalive`] lines, and then a
//! final [`Reply::Ok`] or
//! [`Reply::Error`]. For [`Request::Connect`], the connection becomes a
//! raw stream to the VM after `Ok`. Each request uses a new connection.
//!
//! Host clients connect to a unix socket. Clients in sandboxes connect over
//! TCP, and send their sandbox's token as a line of its own before the
//! request; the daemon reads nothing else until the token checks out, and
//! the request then only reaches that sandbox's VMs, by their names within
//! the sandbox.
//!
//! A sandbox's VMs are networked through a gvproxy in the sandbox, run by
//! the sandbox's network agent. The agent keeps a [`Request::Watch`]
//! connection open to learn which VMs are running, and for each one opens
//! a [`Request::Network`] connection that carries the VM's frames (see
//! [`read_frame`]).

use std::io::{self, BufRead, Read, Write};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

/// Bumped on incompatible changes; the daemon refuses other versions.
pub const PROTOCOL_VERSION: u32 = 6;
/// Requests are small; don't read unbounded lines.
const MAX_LINE: u64 = 64 * 1024;
/// Tokens are 64 hex digits; allow some slack, but not much, since the
/// token line is read from anyone who can reach the port.
const MAX_TOKEN_LINE: u64 = 256;
/// See [`Reply::Keepalive`].
pub const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(5);
/// How long a client waits for a reply line (see [`Reply::Keepalive`]).
pub const REPLY_TIMEOUT: Duration = Duration::from_secs(10);

/// How often [`Request::Watch`] repeats the list when nothing changes.
pub const WATCH_INTERVAL: Duration = Duration::from_secs(10);
/// How often each end of a [`Request::Network`] link sends a heartbeat.
pub const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(5);
/// A [`Request::Network`] link (or a [`Request::Watch`]) that's silent
/// this long is dead. (A close on one side doesn't always reach the other
/// through OpenShell.)
pub const LINK_TIMEOUT: Duration = Duration::from_secs(20);
/// An empty frame: a heartbeat on a network link.
pub const HEARTBEAT: [u8; 4] = [0; 4];
/// Larger than any frame libkrun, qemu or gvproxy sends (64 KiB plus
/// headers).
pub const MAX_FRAME: usize = 1 << 20;

/// Environment variable with the daemon's address, for clients in a sandbox.
pub const ADDR_ENV: &str = "MBOX_DAEMON_ADDR";
/// Environment variable with the sandbox's token.
pub const TOKEN_ENV: &str = "MBOX_DAEMON_TOKEN";

/// The daemon's TCP port. (It's also in the sandbox's network policy; see
/// `crate::feature`.)
pub const DAEMON_PORT: u16 = 29348;

#[derive(Debug, Serialize, Deserialize)]
pub struct Envelope {
    pub protocol: u32,
    /// The client's [`build_id`], to warn about a daemon from another build.
    pub build: String,
    pub request: Request,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "kebab-case")]
pub enum Request {
    /// Host only. Register the sandbox returned by OpenShell. Returns [`RegistrationResult`].
    RegisterSandbox {
        registration: Registration,
        phase: String,
    },
    /// Returns [`Vec<VmInfo>`].
    List,
    /// The images VMs can be created from. Returns [`Vec<ImageSummary>`].
    ListImages,
    /// Returns [`Created`].
    Create {
        image: String,
        slug: String,
        /// Authorized for the VM's `mbox` user.
        ssh_key: String,
        #[serde(default)]
        options: VmOptions,
    },
    /// Change a VM's settings; they take effect at its next start.
    Set {
        slug: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        memory_mib: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cpus: Option<u32>,
    },
    Start {
        slug: String,
    },
    Stop {
        slug: String,
    },
    Restart {
        slug: String,
    },
    Delete {
        slug: String,
    },
    /// A stream to `port` on the VM, starting it if needed. Waits for the
    /// VM to accept the connection.
    Connect {
        slug: String,
        port: u16,
    },
    /// From a sandbox: after `Ok`, the daemon sends the sandbox's running
    /// VMs ([`Vec<NetVm>`]) as a line of JSON, again whenever they change,
    /// and at least every [`WATCH_INTERVAL`]. The client sends a line (any
    /// JSON) at least every [`HEARTBEAT_INTERVAL`] to show it's alive.
    Watch,
    /// From a sandbox: the connection becomes the network link of running
    /// VM `slug` after `Ok`, carrying frames in qemu's framing, plus
    /// heartbeats (empty frames) both ways. A new connection replaces the
    /// VM's previous one.
    Network {
        slug: String,
    },
    /// Stop all VMs and exit.
    Shutdown,
    /// Returns [`Status`].
    Status,
}

/// A sandbox's durable identity, token hash, and configuration references.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Registration {
    pub name: String,
    // Older on-disk records can lack an ID. They never owned VMs.
    #[serde(default)]
    pub sandbox_id: String,
    pub token_sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RegistrationResult {
    Registered,
    /// The lifecycle worker still owns cleanup of this ID.
    Busy {
        sandbox_id: String,
    },
}

/// Settings for a new VM; unset ones get the daemon's defaults.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VmOptions {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_mib: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpus: Option<u32>,
    /// The disk's size; at least the image's (virtual) size.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk_mib: Option<u64>,
    /// Let the guest run VMs of its own (`/dev/kvm`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub nested: bool,
    /// Experimental: images to attach as extra disks.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attach_images: Vec<String>,
}

/// Parse a size like `4096`, `512M`, `8G` or `1T` into MiB. A plain number
/// is in `default_unit` (`'M'` or `'G'`).
pub fn parse_size_mib(s: &str, default_unit: char) -> Result<u64> {
    let s = s.trim();
    let (digits, unit) = match s.char_indices().find(|(_, c)| !c.is_ascii_digit()) {
        Some((i, _)) => (&s[..i], &s[i..]),
        None => (s, ""),
    };
    let unit = match unit {
        "" => default_unit,
        u => {
            let u = u
                .strip_suffix("iB")
                .or_else(|| u.strip_suffix('B'))
                .unwrap_or(u);
            let mut chars = u.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) => c.to_ascii_uppercase(),
                _ => bail!("Bad size '{s}' (use e.g. 512M, 8G)"),
            }
        }
    };
    let n: u64 = digits
        .parse()
        .map_err(|_| anyhow::anyhow!("Bad size '{s}' (use e.g. 512M, 8G)"))?;
    let mib = match unit {
        'M' => Some(n),
        'G' => n.checked_mul(1024),
        'T' => n.checked_mul(1024 * 1024),
        _ => bail!("Bad size '{s}' (use M, G or T)"),
    };
    match mib {
        Some(0) => bail!("Size '{s}' is zero"),
        Some(mib) => Ok(mib),
        None => bail!("Size '{s}' is too large"),
    }
}

/// A size in MiB for showing: `4G`, or `1536M`.
pub fn format_mib(mib: u64) -> String {
    if mib.is_multiple_of(1024) {
        format!("{}G", mib / 1024)
    } else {
        format!("{mib}M")
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum Reply {
    Message {
        text: String,
    },
    /// Sent as soon as the daemon has the request, and then every
    /// [`KEEPALIVE_INTERVAL`] until the final reply, so that a client can
    /// tell a slow operation from a daemon that isn't there (through
    /// OpenShell, connecting succeeds whether or not the daemon is
    /// running).
    Keepalive,
    Ok {
        value: serde_json::Value,
    },
    Error {
        message: String,
    },
}

#[derive(Debug, Serialize, Deserialize)]
pub struct VmInfo {
    pub slug: String,
    pub state: String,
    /// Where to reach the VM from the host, for display.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
}

/// An image VMs can be created from.
#[derive(Debug, Serialize, Deserialize)]
pub struct ImageSummary {
    pub name: String,
    pub description: String,
    /// `rhel` or `fedora`.
    pub os: String,
    /// E.g. `10.2` or `45`.
    pub version: String,
    pub arch: String,
}

/// A running VM, for the network agent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetVm {
    pub slug: String,
    pub mac: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Created {
    /// The name to ssh to.
    pub hostname: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Status {
    pub pid: u32,
    pub build: String,
    pub running_vms: Vec<String>,
}

/// Identifies this build of mbox: the package version plus the
/// executable's size and modification time, so that a rebuilt binary
/// differs from the daemon that is running.
pub fn build_id() -> String {
    let version = env!("CARGO_PKG_VERSION");
    let stamp = std::env::current_exe()
        .and_then(std::fs::metadata)
        .ok()
        .and_then(|m| {
            let mtime = m
                .modified()
                .ok()?
                .duration_since(std::time::UNIX_EPOCH)
                .ok()?;
            Some(format!("{}.{}", mtime.as_secs(), m.len()))
        })
        .unwrap_or_else(|| "unknown".into());
    format!("{version}+{stamp}")
}

pub fn write_line<T: Serialize>(w: &mut impl Write, value: &T) -> Result<()> {
    let mut line = serde_json::to_vec(value)?;
    line.push(b'\n');
    // One write, so a reply isn't split up unnecessarily.
    w.write_all(&line)?;
    w.flush()?;
    Ok(())
}

/// Read one line of JSON; Ok(None) at end of stream.
pub fn read_line<T: DeserializeOwned>(r: &mut impl BufRead) -> Result<Option<T>> {
    let mut line = Vec::new();
    r.by_ref().take(MAX_LINE).read_until(b'\n', &mut line)?;
    if line.is_empty() {
        return Ok(None);
    }
    if line.last() != Some(&b'\n') {
        bail!("Message too long or truncated");
    }
    serde_json::from_slice(&line)
        .map(Some)
        .context("Bad message")
}

/// Read the token line a TCP client sends first.
pub fn read_token(r: &mut impl BufRead) -> Result<String> {
    let mut line = Vec::new();
    r.by_ref()
        .take(MAX_TOKEN_LINE)
        .read_until(b'\n', &mut line)?;
    if line.pop() != Some(b'\n') {
        bail!("No token");
    }
    String::from_utf8(line).context("Bad token")
}

pub fn write_token(w: &mut impl Write, token: &str) -> Result<()> {
    if token.contains('\n') || token.len() as u64 >= MAX_TOKEN_LINE {
        bail!("Bad token");
    }
    w.write_all(format!("{token}\n").as_bytes())?;
    Ok(())
}

/// Read one frame (with its 4-byte big-endian length prefix, qemu's
/// framing) into `buf`; Ok(false) at a clean end of stream. An empty
/// frame (length 0) is a heartbeat.
pub fn read_frame(r: &mut impl Read, buf: &mut Vec<u8>) -> io::Result<bool> {
    let mut len = [0u8; 4];
    match r.read_exact(&mut len) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(false),
        Err(e) => return Err(e),
    }
    let n = u32::from_be_bytes(len) as usize;
    if n > MAX_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("frame of {n} bytes"),
        ));
    }
    buf.clear();
    buf.extend_from_slice(&len);
    buf.resize(4 + n, 0);
    r.read_exact(&mut buf[4..])?;
    Ok(true)
}

/// Whether a frame read by [`read_frame`] is a heartbeat.
pub fn is_heartbeat(frame: &[u8]) -> bool {
    frame.len() == 4
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let mut buf = vec![];
        let env = Envelope {
            protocol: PROTOCOL_VERSION,
            build: "x".into(),
            request: Request::Connect {
                slug: "a".into(),
                port: 22,
            },
        };
        write_line(&mut buf, &env).unwrap();
        assert!(buf.ends_with(b"\n"));
        let text = String::from_utf8(buf.clone()).unwrap();
        assert!(text.contains(r#""op":"connect""#), "{text}");
        let mut r = &buf[..];
        let back: Envelope = read_line(&mut r).unwrap().unwrap();
        assert!(matches!(back.request, Request::Connect { port: 22, .. }));
        assert!(read_line::<Envelope>(&mut r).unwrap().is_none());
    }

    #[test]
    fn frames() {
        let data = [0, 0, 0, 3, b'a', b'b', b'c', 0, 0, 0, 0, 0, 0];
        let mut r = &data[..];
        let mut buf = vec![];
        assert!(read_frame(&mut r, &mut buf).unwrap());
        assert_eq!(buf, [0, 0, 0, 3, b'a', b'b', b'c']);
        assert!(!is_heartbeat(&buf));
        assert!(read_frame(&mut r, &mut buf).unwrap());
        assert_eq!(buf, HEARTBEAT);
        assert!(is_heartbeat(&buf));
        let big = (MAX_FRAME as u32 + 1).to_be_bytes();
        assert!(read_frame(&mut &big[..], &mut buf).is_err());
        assert!(!read_frame(&mut &[][..], &mut buf).unwrap());
    }

    #[test]
    fn tokens() {
        let mut buf = vec![];
        write_token(&mut buf, "abc").unwrap();
        buf.extend_from_slice(b"{}\n");
        let mut r = &buf[..];
        assert_eq!(read_token(&mut r).unwrap(), "abc");
        assert_eq!(r, b"{}\n");
        assert!(read_token(&mut &b"abc"[..]).is_err());
        assert!(read_token(&mut &vec![b'x'; 1000][..]).is_err());
        assert!(write_token(&mut vec![], "a\nb").is_err());
    }

    #[test]
    fn sizes() {
        assert_eq!(parse_size_mib("4096", 'M').unwrap(), 4096);
        assert_eq!(parse_size_mib("20", 'G').unwrap(), 20 * 1024);
        assert_eq!(parse_size_mib("8G", 'M').unwrap(), 8192);
        assert_eq!(parse_size_mib("8g", 'M').unwrap(), 8192);
        assert_eq!(parse_size_mib("8GiB", 'M').unwrap(), 8192);
        assert_eq!(parse_size_mib("512M", 'G').unwrap(), 512);
        assert_eq!(parse_size_mib("1T", 'M').unwrap(), 1 << 20);
        for bad in [
            "",
            "G",
            "8X",
            "8GG",
            "-1G",
            "1.5G",
            "0",
            "99999999999999999T",
        ] {
            assert!(parse_size_mib(bad, 'M').is_err(), "{bad}");
        }
        assert_eq!(format_mib(8192), "8G");
        assert_eq!(format_mib(1536), "1536M");
    }

    #[test]
    fn old_create_request() {
        // A create without options gets the defaults.
        let req: Request =
            serde_json::from_str(r#"{"op":"create","image":"i","slug":"s","ssh_key":"k"}"#)
                .unwrap();
        let Request::Create { options, .. } = req else {
            panic!()
        };
        assert_eq!(options, VmOptions::default());
    }

    #[test]
    fn long_line() {
        let long = vec![b'x'; MAX_LINE as usize + 10];
        assert!(read_line::<Reply>(&mut &long[..]).is_err());
    }
}
