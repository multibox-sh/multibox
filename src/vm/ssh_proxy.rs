//! `mbox vm ssh-proxy`: an ssh ProxyCommand that connects to a VM by name.
//!
//! With
//!
//! ```text
//! Host *.mbox.test
//!     ProxyCommand mbox vm ssh-proxy %h %p
//! ```
//!
//! in `~/.ssh/config`, `ssh <slug>.mbox.test` reaches the VM however the
//! backend provides (through gvproxy for krunkit, by IP address for
//! libvirt); a stopped VM is started first.

use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

use anyhow::{Result, bail};

use super::{VmState, record};
use crate::paths::Dirs;

/// Domain for VM hostnames: `<slug>.mbox.test`.
pub const DOMAIN: &str = "mbox.test";
/// How long to wait for a (possibly just started) VM to have an address
/// and accept connections.
const TIMEOUT: Duration = Duration::from_secs(120);
const RETRY: Duration = Duration::from_secs(1);

/// A connection to a port on a VM.
pub enum Conn {
    Tcp(TcpStream),
    Unix(UnixStream),
}

impl Conn {
    fn try_clone(&self) -> io::Result<Conn> {
        Ok(match self {
            Conn::Tcp(s) => Conn::Tcp(s.try_clone()?),
            Conn::Unix(s) => Conn::Unix(s.try_clone()?),
        })
    }

    fn shutdown_write(&self) -> io::Result<()> {
        match self {
            Conn::Tcp(s) => s.shutdown(Shutdown::Write),
            Conn::Unix(s) => s.shutdown(Shutdown::Write),
        }
    }
}

impl Read for Conn {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Conn::Tcp(s) => s.read(buf),
            Conn::Unix(s) => s.read(buf),
        }
    }
}

impl Write for Conn {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Conn::Tcp(s) => s.write(buf),
            Conn::Unix(s) => s.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Conn::Tcp(s) => s.flush(),
            Conn::Unix(s) => s.flush(),
        }
    }
}

/// The VM name from a hostname: `<slug>.mbox.test`, or a bare `<slug>`.
pub fn slug_from_host(host: &str) -> Result<String> {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    match host.split_once('.') {
        None => Ok(host),
        Some((slug, DOMAIN)) => Ok(slug.to_string()),
        Some(_) => bail!("'{host}' is not a VM hostname (expected <name>.{DOMAIN})"),
    }
}

pub fn ssh_proxy(dirs: &Dirs, host: &str, port: u16) -> Result<()> {
    let slug = slug_from_host(host)?;
    let rec = record(dirs, &slug)?;
    let backend = rec.backend;
    match backend.state(dirs, &rec)? {
        VmState::Running => {}
        VmState::Stopped => backend.start(dirs, &rec)?,
        other => bail!("VM '{slug}' is {other}"),
    }

    let deadline = Instant::now() + TIMEOUT;
    let conn = loop {
        match backend.connect(dirs, &rec, port)? {
            Ok(conn) => break conn,
            // Expected while the VM is booting.
            Err(e) if Instant::now() >= deadline => {
                bail!("Can't connect to VM '{slug}': {e}")
            }
            Err(_) => {}
        }
        std::thread::sleep(RETRY);
    };
    relay(conn)
}

/// Copy stdin to the connection and the connection to stdout until the
/// remote end closes.
fn relay(stream: Conn) -> Result<()> {
    let mut to_remote = stream.try_clone()?;
    std::thread::spawn(move || {
        let _ = copy(&mut io::stdin().lock(), &mut to_remote);
        let _ = to_remote.shutdown_write();
    });
    let mut from_remote = stream;
    copy(&mut from_remote, &mut io::stdout().lock())?;
    Ok(())
}

/// Like io::copy, but flushes after every write: stdout is line-buffered,
/// and ssh's traffic is binary.
fn copy(from: &mut impl Read, to: &mut impl Write) -> io::Result<()> {
    let mut buf = [0u8; 32 * 1024];
    loop {
        let n = match from.read(&mut buf) {
            Ok(0) => return Ok(()),
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        to.write_all(&buf[..n])?;
        to.flush()?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts() {
        assert_eq!(slug_from_host("my-test.mbox.test").unwrap(), "my-test");
        assert_eq!(slug_from_host("My-Test.MBOX.test.").unwrap(), "my-test");
        assert_eq!(slug_from_host("my-test").unwrap(), "my-test");
        assert!(slug_from_host("my-test.example.com").is_err());
        assert!(slug_from_host("a.b.mbox.test").is_err());
    }

    #[test]
    fn copies() {
        let mut out = vec![];
        copy(&mut &b"hello"[..], &mut out).unwrap();
        assert_eq!(out, b"hello");
    }
}
