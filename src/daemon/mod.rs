//! The mbox daemon: owns all VMs as its children.
//!
//! It listens on a unix socket in the runtime directory (whose 0700 mode is
//! the access control) and serves one request per connection (see
//! [`protocol`]), each on its own thread. When it exits, on SIGTERM, SIGINT
//! or SIGHUP or a [`Request::Shutdown`], it stops all its VMs first. At
//! startup it stops VMs left behind by a daemon that crashed.
//!
//! `mbox vm` commands start it in the background if it isn't running; `mbox
//! daemon run` runs it in the foreground.

pub mod client;
pub mod protocol;

use std::fs::{self, File};
use std::io::{BufRead, BufReader, Write};
use std::net::Shutdown;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

use anyhow::{Context, Result, anyhow};
use rustix::fs::{FlockOperation, flock};
use serde::Serialize;
use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
use signal_hook::iterator::Signals;

use crate::paths::Dirs;
use crate::vm::manager::Manager;
use protocol::{
    Envelope, PROTOCOL_VERSION, Reply, Request, Status, build_id, read_line, write_line,
};

/// Log a line to the daemon's stderr (its log file when started in the
/// background).
macro_rules! log {
    ($($arg:tt)*) => {
        eprintln!("{} {}", $crate::paths::now(), format_args!($($arg)*))
    };
}
pub(crate) use log;

/// The daemon's build, as of when it started (the executable may be
/// replaced while it runs).
static BUILD: OnceLock<String> = OnceLock::new();

fn daemon_build() -> &'static str {
    BUILD.get_or_init(build_id)
}

/// Run the daemon in the foreground until it is told to exit.
pub fn run(dirs: Dirs) -> Result<()> {
    let runtime = dirs.runtime_dir()?;
    let lock_path = runtime.join("daemon.lock");
    let lock = File::create(&lock_path)
        .with_context(|| format!("Can't create {}", lock_path.display()))?;
    flock(&lock, FlockOperation::NonBlockingLockExclusive)
        .map_err(|_| anyhow!("The mbox daemon is already running"))?;

    let sock = client::socket(&dirs);
    let _ = fs::remove_file(&sock);
    log!(
        "mbox daemon {} starting (pid {})",
        daemon_build(),
        std::process::id()
    );
    let mgr = Manager::new(dirs);
    mgr.stop_orphans()?;
    let listener =
        UnixListener::bind(&sock).with_context(|| format!("Can't listen on {}", sock.display()))?;

    let mut signals = Signals::new([SIGTERM, SIGINT, SIGHUP])?;
    {
        let mgr = mgr.clone();
        let sock = sock.clone();
        std::thread::spawn(move || {
            if let Some(signal) = signals.forever().next() {
                log!("Got signal {signal}; shutting down");
                shutdown(&mgr, &sock, || {});
            }
        });
    }

    log!("Listening on {}", sock.display());
    for conn in listener.incoming() {
        match conn {
            Ok(stream) => {
                let mgr = mgr.clone();
                let sock = sock.clone();
                std::thread::spawn(move || {
                    if let Err(e) = handle(stream, &mgr, &sock) {
                        log!("Connection failed: {e:#}");
                    }
                });
            }
            Err(e) => log!("accept failed: {e}"),
        }
    }
    drop(lock);
    Ok(())
}

/// Stop all VMs, call `before_exit`, and exit.
fn shutdown(mgr: &Manager, sock: &Path, before_exit: impl FnOnce()) -> ! {
    mgr.shutdown();
    let _ = fs::remove_file(sock);
    before_exit();
    log!("Exiting");
    std::process::exit(0)
}

fn ok<T: Serialize>(value: T) -> Result<serde_json::Value> {
    Ok(serde_json::to_value(value)?)
}

fn handle(stream: UnixStream, mgr: &Arc<Manager>, sock: &Path) -> Result<()> {
    let writer = Mutex::new(stream.try_clone()?);
    let send = |reply: &Reply| write_line(&mut *writer.lock().unwrap(), reply);
    let mut reader = BufReader::new(stream);
    let env: Envelope = match read_line(&mut reader) {
        Ok(Some(env)) => env,
        Ok(None) => return Ok(()),
        Err(e) => {
            return send(&Reply::Error {
                message: format!("{e:#}"),
            });
        }
    };
    if env.protocol != PROTOCOL_VERSION {
        return send(&Reply::Error {
            message: format!(
                "The mbox daemon speaks protocol {PROTOCOL_VERSION}, but this mbox speaks {}; \
                 restart the daemon with 'mbox daemon stop' (this stops all VMs)",
                env.protocol
            ),
        });
    }
    if env.build != daemon_build() {
        send(&Reply::Message {
            text: "mbox: warning: the mbox daemon is from a different build; restart it \
                   with 'mbox daemon stop' (this stops all VMs)"
                .into(),
        })?;
    }
    // Progress goes to the log and the client; a client that has gone away
    // doesn't stop the operation.
    let say = |text: &str| {
        log!("{text}");
        let _ = send(&Reply::Message { text: text.into() });
    };
    let finish = |result: Result<serde_json::Value>| match result {
        Ok(value) => send(&Reply::Ok { value }),
        Err(e) => {
            log!("Error: {e:#}");
            send(&Reply::Error {
                message: format!("{e:#}"),
            })
        }
    };

    match env.request {
        Request::Connect { slug, port } => match mgr.connect(&slug, port, &say) {
            Ok(vm) => {
                finish(ok(()))?;
                splice(reader, vm)
            }
            Err(e) => finish(Err(e)),
        },
        Request::Shutdown => {
            say("Stopping all VMs and exiting");
            shutdown(mgr, sock, || {
                let _ = finish(ok(()));
            })
        }
        Request::List => finish(mgr.list().and_then(ok)),
        Request::Status => finish(ok(Status {
            pid: std::process::id(),
            build: daemon_build().into(),
            running_vms: mgr.running_names(),
        })),
        Request::Create {
            image,
            slug,
            ssh_key,
        } => finish(mgr.create(&image, &slug, &ssh_key, &say).and_then(ok)),
        Request::Start { slug } => finish(mgr.start(&slug, &say).and_then(ok)),
        Request::Stop { slug } => finish(mgr.stop(&slug, &say).and_then(ok)),
        Request::Restart { slug } => finish(mgr.restart(&slug, &say).and_then(ok)),
        Request::Delete { slug } => finish(mgr.delete(&slug, &say).and_then(ok)),
    }
}

/// Copy between the client (including anything already buffered from it)
/// and the VM until both directions are done.
fn splice(mut client: BufReader<UnixStream>, vm: UnixStream) -> Result<()> {
    let mut vm_writer = vm.try_clone()?;
    vm_writer.write_all(client.buffer())?;
    let buffered = client.buffer().len();
    client.consume(buffered);
    let mut client_reader = client.into_inner();
    let mut client_writer = client_reader.try_clone()?;
    let mut vm_reader = vm;
    let upstream = std::thread::spawn(move || {
        let _ = std::io::copy(&mut client_reader, &mut vm_writer);
        let _ = vm_writer.shutdown(Shutdown::Write);
    });
    let _ = std::io::copy(&mut vm_reader, &mut client_writer);
    let _ = client_writer.shutdown(Shutdown::Write);
    let _ = upstream.join();
    Ok(())
}
