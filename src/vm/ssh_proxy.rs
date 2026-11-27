//! `mbox vm ssh-proxy`: an ssh ProxyCommand that connects to a VM by name.
//!
//! With
//!
//! ```text
//! Host *.mbox.test
//!     ProxyCommand mbox vm ssh-proxy %h %p
//! ```
//!
//! in `~/.ssh/config`, `ssh <slug>.mbox.test` reaches the VM through the
//! daemon (which reaches it through the VM's gvproxy); a stopped VM is
//! started first. In a sandbox, the same works for the sandbox's VMs.
//! (The host can't connect to a sandbox's VMs: once their network is the
//! sandbox's gvproxy, the host has no path to them.)

use std::io::{self, BufRead, Read, Write};
use std::net::Shutdown;

use anyhow::{Result, bail};

use crate::daemon::client;
use crate::daemon::protocol::Request;
use crate::paths::Dirs;

/// Domain for VM hostnames: `<slug>.mbox.test`.
pub const DOMAIN: &str = "mbox.test";

/// The VM name from a hostname: `<name>.mbox.test`, or a bare `<name>`.
pub fn slug_from_host(host: &str) -> Result<String> {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    let name = host
        .strip_suffix(DOMAIN)
        .and_then(|h| h.strip_suffix('.'))
        .unwrap_or(&host);
    if super::validate_slug(name).is_err() {
        bail!("'{host}' is not a VM hostname (expected <name>.{DOMAIN})");
    }
    Ok(name.to_string())
}

pub fn ssh_proxy(dirs: &Dirs, host: &str, port: u16) -> Result<()> {
    let slug = slug_from_host(host)?;
    let mut reader = client::stream(dirs, Request::Connect { slug, port })?;
    let mut to_remote = reader.get_ref().try_clone()?;
    std::thread::spawn(move || {
        let _ = copy(&mut io::stdin().lock(), &mut to_remote);
        let _ = to_remote.shutdown(Shutdown::Write);
    });
    let mut stdout = io::stdout().lock();
    // What the reader already has buffered comes first.
    let buffered = reader.buffer().to_vec();
    reader.consume(buffered.len());
    stdout.write_all(&buffered)?;
    stdout.flush()?;
    copy(reader.get_mut(), &mut stdout)?;
    Ok(())
}

/// Like io::copy, but flushes after every write: stdout is line-buffered,
/// and ssh's traffic is binary.
pub fn copy(from: &mut impl Read, to: &mut impl Write) -> io::Result<()> {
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
        assert!(slug_from_host("mbox.test").is_err());
    }

    #[test]
    fn copies() {
        let mut out = vec![];
        copy(&mut &b"hello"[..], &mut out).unwrap();
        assert_eq!(out, b"hello");
    }
}
