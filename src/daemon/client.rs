//! Talking to the daemon, starting it if it isn't running.
//!
//! In a sandbox, [`ADDR_ENV`] and [`TOKEN_ENV`] are
//! set, and the client connects to the daemon on the host over TCP with
//! the token instead.

use std::io::{BufReader, ErrorKind};
use std::net::TcpStream;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use serde::de::DeserializeOwned;

use super::conn::Conn;
use super::protocol::{
    ADDR_ENV, Envelope, PROTOCOL_VERSION, Reply, Request, TOKEN_ENV, build_id, read_line,
    write_line, write_token,
};
use crate::exec::command;
use crate::paths::Dirs;
use crate::vm::process;

/// How long to wait for a daemon we started. Long enough for it to stop
/// VMs left from a crashed daemon first.
const START_TIMEOUT: Duration = Duration::from_secs(60);
const LOG: &str = "daemon.log";

pub fn socket(dirs: &Dirs) -> PathBuf {
    dirs.runtime.join("daemon.sock")
}

pub fn log_file(dirs: &Dirs) -> PathBuf {
    dirs.data.join(LOG)
}

/// The daemon's address and a token, when running in a sandbox.
fn remote() -> Result<Option<(String, String)>> {
    let get = |name| std::env::var(name).ok().filter(|v| !v.is_empty());
    match (get(ADDR_ENV), get(TOKEN_ENV)) {
        (Some(addr), Some(token)) => Ok(Some((addr, token))),
        (None, None) => Ok(None),
        _ => bail!("Set both {ADDR_ENV} and {TOKEN_ENV}, or neither"),
    }
}

fn connect_remote(addr: &str, token: &str) -> Result<Conn> {
    let stream = TcpStream::connect(addr)
        .with_context(|| format!("Can't connect to the mbox daemon at {addr}"))?;
    stream.set_nodelay(true)?;
    let mut conn = Conn::Tcp(stream);
    write_token(&mut conn, token)?;
    Ok(conn)
}

/// A connection to the daemon, or None if it isn't running.
fn try_connect(dirs: &Dirs) -> Result<Option<Conn>> {
    if let Some((addr, token)) = remote()? {
        return connect_remote(&addr, &token).map(Some);
    }
    Ok(try_connect_local(dirs)?.map(Conn::Unix))
}

fn try_connect_local(dirs: &Dirs) -> Result<Option<UnixStream>> {
    let path = socket(dirs);
    match UnixStream::connect(&path) {
        Ok(stream) => Ok(Some(stream)),
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::ConnectionRefused) => {
            Ok(None)
        }
        Err(e) => Err(e).with_context(|| format!("Can't connect to {}", path.display())),
    }
}

/// A connection to the daemon, starting it in the background if needed.
fn connect(dirs: &Dirs) -> Result<Conn> {
    if let Some(conn) = try_connect(dirs)? {
        return Ok(conn);
    }
    Ok(Conn::Unix(start(dirs)?))
}

/// Whether the daemon is running (on this host).
pub fn is_running(dirs: &Dirs) -> Result<bool> {
    Ok(try_connect_local(dirs)?.is_some())
}

/// Start the daemon in the background, detached from the terminal, and
/// wait until it accepts connections. Returns a connection to it.
pub fn start(dirs: &Dirs) -> Result<UnixStream> {
    let exe = std::env::current_exe().context("Can't find the mbox executable")?;
    let log = log_file(dirs);
    std::fs::create_dir_all(&dirs.data)?;
    eprintln!("Starting the mbox daemon (log: {})", log.display());
    // Detached: the daemon stops all VMs on SIGHUP, which closing the
    // terminal could otherwise send it.
    let mut child = process::spawn_detached(
        command(&crate::argv![exe, "daemon", "run", "--foreground"]),
        &log,
    )?;
    let deadline = Instant::now() + START_TIMEOUT;
    let mut exited_at = None;
    loop {
        if let Some(stream) = try_connect_local(dirs)? {
            return Ok(stream);
        }
        // If it exited, another daemon may have just won the race to
        // start; give that one a moment.
        if exited_at.is_none() && child.try_wait()?.is_some() {
            exited_at = Some(Instant::now());
        }
        let gave_up = exited_at.is_some_and(|t| t.elapsed() > Duration::from_secs(5));
        if gave_up || Instant::now() >= deadline {
            bail!("The mbox daemon didn't start; see {}", log.display());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Send `request` and read replies up to the final one, printing progress
/// messages. Returns the result and the reader (positioned after it).
fn exchange(stream: Conn, request: Request) -> Result<(serde_json::Value, BufReader<Conn>)> {
    let mut writer = stream.try_clone()?;
    write_line(
        &mut writer,
        &Envelope {
            protocol: PROTOCOL_VERSION,
            build: build_id(),
            request,
        },
    )?;
    let mut reader = BufReader::new(stream);
    loop {
        match read_line::<Reply>(&mut reader).context("Reading from the mbox daemon")? {
            Some(Reply::Message { text }) => eprintln!("{text}"),
            Some(Reply::Keepalive) => {}
            Some(Reply::Ok { value }) => return Ok((value, reader)),
            Some(Reply::Error { message }) => return Err(anyhow!(message)),
            None => bail!("The mbox daemon closed the connection"),
        }
    }
}

/// Make a request, starting the daemon if needed.
pub fn request<T: DeserializeOwned>(dirs: &Dirs, request: Request) -> Result<T> {
    let (value, _) = exchange(connect(dirs)?, request)?;
    Ok(serde_json::from_value(value)?)
}

/// Make a host-only request over the local Unix socket.
pub(crate) fn host_request<T: DeserializeOwned>(dirs: &Dirs, request: Request) -> Result<T> {
    let stream = match try_connect_local(dirs)? {
        Some(stream) => stream,
        None => start(dirs)?,
    };
    let (value, _) = exchange(Conn::Unix(stream), request)?;
    Ok(serde_json::from_value(value)?)
}

/// Whether requests go to a daemon on the host from a sandbox.
pub fn is_remote() -> bool {
    remote().is_ok_and(|r| r.is_some())
}

/// Make a request if the daemon is running; None if it isn't.
pub fn try_request<T: DeserializeOwned>(dirs: &Dirs, request: Request) -> Result<Option<T>> {
    let Some(stream) = try_connect(dirs)? else {
        return Ok(None);
    };
    let (value, _) = exchange(stream, request)?;
    Ok(Some(serde_json::from_value(value)?))
}

/// Make a request whose connection becomes a stream (see
/// [`Request::Connect`]). The reader may already hold some of the stream.
pub fn stream(dirs: &Dirs, request: Request) -> Result<BufReader<Conn>> {
    let (_, reader) = exchange(connect(dirs)?, request)?;
    Ok(reader)
}
