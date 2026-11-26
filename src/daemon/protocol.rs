//! The daemon protocol.
//!
//! A client connects to the daemon's socket and sends one request as a
//! line of JSON. The daemon answers with any number of [`Reply::Message`]
//! lines (progress, for the user) and then a final [`Reply::Ok`] or
//! [`Reply::Error`]. For [`Request::Connect`], the connection becomes a
//! raw stream to the VM after `Ok`. Each request uses a new connection.

use std::io::{BufRead, Read, Write};

use anyhow::{Context, Result, bail};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

/// Bumped on incompatible changes; the daemon refuses other versions.
pub const PROTOCOL_VERSION: u32 = 1;
/// Requests are small; don't read unbounded lines.
const MAX_LINE: u64 = 64 * 1024;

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
    /// Returns [`Vec<VmInfo>`].
    List,
    /// Returns [`Created`].
    Create {
        image: String,
        slug: String,
        /// Authorized for the VM's `mbox` user.
        ssh_key: String,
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
    /// Stop all VMs and exit.
    Shutdown,
    /// Returns [`Status`].
    Status,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum Reply {
    Message { text: String },
    Ok { value: serde_json::Value },
    Error { message: String },
}

#[derive(Debug, Serialize, Deserialize)]
pub struct VmInfo {
    pub slug: String,
    pub state: String,
    /// Where to reach the VM from the host, for display.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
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
    fn long_line() {
        let long = vec![b'x'; MAX_LINE as usize + 10];
        assert!(read_line::<Reply>(&mut &long[..]).is_err());
    }
}
