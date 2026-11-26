//! Talking to the daemon, starting it if it isn't running.

use std::io::{BufReader, ErrorKind};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use serde::de::DeserializeOwned;

use super::protocol::{
    Envelope, PROTOCOL_VERSION, Reply, Request, build_id, read_line, write_line,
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

/// A connection to the daemon, or None if it isn't running.
fn try_connect(dirs: &Dirs) -> Result<Option<UnixStream>> {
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
fn connect(dirs: &Dirs) -> Result<UnixStream> {
    if let Some(stream) = try_connect(dirs)? {
        return Ok(stream);
    }
    let exe = std::env::current_exe().context("Can't find the mbox executable")?;
    let log = log_file(dirs);
    std::fs::create_dir_all(&dirs.data)?;
    eprintln!("Starting the mbox daemon (log: {})", log.display());
    let mut child = process::spawn(command(&crate::argv![exe, "daemon", "run"]), &log)?;
    let deadline = Instant::now() + START_TIMEOUT;
    let mut exited_at = None;
    loop {
        if let Some(stream) = try_connect(dirs)? {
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
fn exchange(
    stream: UnixStream,
    request: Request,
) -> Result<(serde_json::Value, BufReader<UnixStream>)> {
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
pub fn stream(dirs: &Dirs, request: Request) -> Result<BufReader<UnixStream>> {
    let (_, reader) = exchange(connect(dirs)?, request)?;
    Ok(reader)
}
