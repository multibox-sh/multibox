//! The mbox daemon: owns all VMs as its children.
//!
//! It listens on a unix socket in the runtime directory (whose 0700 mode is
//! the access control) for the host, and on a TCP port for sandboxes, which
//! authenticate with their token (see [`SandboxTable`]). It serves one request
//! per connection (see [`protocol`]), each on its own thread. When it exits,
//! on SIGTERM, SIGINT or SIGHUP or a [`Request::Shutdown`], it stops its VMs. At
//! startup it stops VMs left behind by a daemon that crashed.
//!
//! Sandbox creation, host VM commands and `mbox daemon run` start it in the
//! background, logging to `daemon.log`. Use `mbox daemon run --foreground` to
//! run it in the foreground.

pub mod client;
pub mod conn;
pub mod protocol;

use std::fs::{self, File};
use std::io::{BufRead, BufReader, Write};
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use rustix::fs::{FlockOperation, flock};
use serde::Serialize;
use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
use signal_hook::iterator::Signals;

use crate::paths::Dirs;
use crate::sandbox::table::SandboxTable;
use crate::vm::manager::{Manager, Scope};
use conn::Conn;
use protocol::{
    DAEMON_PORT, Envelope, KEEPALIVE_INTERVAL, LINK_TIMEOUT, PROTOCOL_VERSION, Reply, Request,
    Status, build_id, read_line, read_token, write_line,
};

/// How long a client has to send its token and request.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
/// How often to look for sandboxes that are gone.
const RECONCILE_INTERVAL: Duration = Duration::from_secs(30);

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
    // Sandboxes reach the host through podman's network and authenticate by token.
    // Bind TCP before publishing the host socket used to detect daemon startup.
    let tcp = TcpListener::bind((Ipv4Addr::UNSPECIFIED, DAEMON_PORT))
        .with_context(|| format!("Can't listen on port {DAEMON_PORT}"))?;
    let sandboxes = Arc::new(SandboxTable::load(&dirs)?);
    let mgr = Manager::new(dirs, sandboxes.clone());
    mgr.stop_orphans()?;
    let listener =
        UnixListener::bind(&sock).with_context(|| format!("Can't listen on {}", sock.display()))?;
    log!("Listening on port {DAEMON_PORT}");
    {
        let mgr = mgr.clone();
        let sock = sock.clone();
        let sandboxes = sandboxes.clone();
        std::thread::spawn(move || serve_tcp(tcp, mgr, sandboxes, sock));
    }

    {
        let mgr = mgr.clone();
        std::thread::spawn(move || reconcile_loop(&mgr));
    }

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
                let sandboxes = sandboxes.clone();
                std::thread::spawn(move || {
                    if let Err(e) = handle_unix(stream, &mgr, &sandboxes, &sock) {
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

/// Now and then, stop the VMs of sandboxes that aren't Ready and delete
/// those of sandboxes that are gone (see [`Manager::reconcile`]).
fn reconcile_loop(mgr: &Manager) {
    let mut last_error = None;
    loop {
        let result = mgr.reconcile(|| {
            let openshell = crate::exec::find_exe("openshell")?;
            crate::openshell::list_sandboxes(&openshell)
        });
        // Report a persistent problem once, not every time.
        let error = result.err().map(|e| format!("{e:#}"));
        if let Some(e) = &error
            && error != last_error
        {
            log!("Can't check the state of sandboxes: {e}");
        }
        last_error = error;
        std::thread::sleep(RECONCILE_INTERVAL);
    }
}

fn serve_tcp(
    listener: TcpListener,
    mgr: Arc<Manager>,
    sandboxes: Arc<SandboxTable>,
    sock: PathBuf,
) {
    for conn in listener.incoming() {
        match conn {
            Ok(stream) => {
                let mgr = mgr.clone();
                let sock = sock.clone();
                let sandboxes = sandboxes.clone();
                std::thread::spawn(move || {
                    let peer = stream
                        .peer_addr()
                        .map_or_else(|_| "?".into(), |a| a.to_string());
                    if let Err(e) = handle_tcp(stream, &mgr, &sandboxes, &sock) {
                        log!("Connection from {peer} failed: {e:#}");
                    }
                });
            }
            Err(e) => log!("TCP accept failed: {e}"),
        }
    }
}

fn handle_unix(
    stream: UnixStream,
    mgr: &Arc<Manager>,
    sandboxes: &SandboxTable,
    sock: &Path,
) -> Result<()> {
    let conn = Conn::Unix(stream);
    let reader = BufReader::new(conn.try_clone()?);
    handle(conn, reader, Scope::Host, mgr, sandboxes, sock)
}

/// A connection from a sandbox: check its token before anything else.
fn handle_tcp(
    stream: TcpStream,
    mgr: &Arc<Manager>,
    sandboxes: &SandboxTable,
    sock: &Path,
) -> Result<()> {
    stream.set_nodelay(true)?;
    let conn = Conn::Tcp(stream);
    conn.set_read_timeout(Some(REQUEST_TIMEOUT))?;
    let mut reader = BufReader::new(conn.try_clone()?);
    let mut writer = conn.try_clone()?;
    let token = read_token(&mut reader).map_err(|e| {
        let timed_out = e.downcast_ref::<std::io::Error>().is_some_and(|e| {
            matches!(
                e.kind(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
            )
        });
        if timed_out {
            anyhow!("timed out waiting for the token")
        } else {
            e
        }
    })?;
    let Some(sandbox) = sandboxes.authenticate(&token) else {
        write_line(
            &mut writer,
            &Reply::Error {
                message: "Invalid token".into(),
            },
        )?;
        anyhow::bail!("invalid token");
    };
    handle(conn, reader, Scope::Sandbox(sandbox), mgr, sandboxes, sock)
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

fn handle(
    conn: Conn,
    mut reader: BufReader<Conn>,
    scope: Scope,
    mgr: &Arc<Manager>,
    sandboxes: &SandboxTable,
    sock: &Path,
) -> Result<()> {
    // Replies, up to the final one (after which the connection may be a
    // stream, so nothing else may be written).
    let out = Arc::new(Mutex::new(Out {
        conn: conn.try_clone()?,
        done: false,
    }));
    let send = |reply: &Reply| out.lock().unwrap().send(reply, false);
    let env: Envelope = match read_line(&mut reader) {
        Ok(Some(env)) => env,
        Ok(None) => return Ok(()),
        Err(e) => {
            return send(&Reply::Error {
                message: format!("{e:#}"),
            });
        }
    };
    // Shutdown always works from the host, so that 'mbox daemon stop' from
    // a newer mbox can stop an older daemon (which is what the error below
    // tells the user to do).
    let shutdown_from_host =
        matches!(env.request, Request::Shutdown) && matches!(scope, Scope::Host);
    if env.protocol != PROTOCOL_VERSION && !shutdown_from_host {
        let fix = match scope {
            // Its client is built into the sandbox's image.
            Scope::Sandbox(_) => "the sandbox needs to be recreated with the current mbox",
            Scope::Host => "restart the daemon with 'mbox daemon stop' (this stops all VMs)",
        };
        return send(&Reply::Error {
            message: format!(
                "The mbox daemon speaks protocol {PROTOCOL_VERSION}, but this mbox speaks {}; \
                 {fix}",
                env.protocol
            ),
        });
    }
    // Operations can take a long time, and streams can be idle.
    conn.set_read_timeout(None)?;
    // Show the client we're here and working, so it can tell a slow
    // operation from a daemon that isn't there.
    {
        let out = out.clone();
        std::thread::spawn(move || {
            while out.lock().unwrap().send(&Reply::Keepalive, false).is_ok() {
                std::thread::sleep(KEEPALIVE_INTERVAL);
            }
        });
    }
    if let Scope::Sandbox(sandbox) = &scope {
        if matches!(
            env.request,
            Request::Shutdown | Request::Status | Request::RegisterSandbox { .. }
        ) {
            return send(&Reply::Error {
                message: "Not allowed from a sandbox".into(),
            });
        }
        log!("Request from sandbox {}: {:?}", sandbox.name, env.request);
    } else if env.build != daemon_build() {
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
    let finish = |result: Result<serde_json::Value>| {
        let reply = match result {
            Ok(value) => Reply::Ok { value },
            Err(e) => {
                log!("Error: {e:#}");
                Reply::Error {
                    message: format!("{e:#}"),
                }
            }
        };
        out.lock().unwrap().send(&reply, true)
    };

    let scope = &scope;
    match env.request {
        Request::Connect { slug, port } => match mgr.connect(scope, &slug, port, &say) {
            Ok(vm) => {
                finish(ok(()))?;
                splice(reader, vm)
            }
            Err(e) => finish(Err(e)),
        },
        Request::Watch => {
            finish(ok(()))?;
            // The client sends a line now and then; when it stops, it's
            // gone, and closing the connection ends the watch.
            let closer = conn.try_clone()?;
            std::thread::spawn(move || {
                let _ = closer.set_read_timeout(Some(LINK_TIMEOUT));
                while let Ok(Some(_)) = read_line::<serde_json::Value>(&mut reader) {}
                let _ = closer.shutdown(Shutdown::Both);
            });
            let mut writer = conn.try_clone()?;
            mgr.watch(scope, |vms| write_line(&mut writer, &vms));
            Ok(())
        }
        Request::Network { slug } => {
            let Conn::Tcp(stream) = conn.try_clone()? else {
                return finish(Err(anyhow!("Only for sandboxes")));
            };
            if !reader.buffer().is_empty() {
                return finish(Err(anyhow!("Unexpected data before the network link")));
            }
            // Say Ok before attaching, so no frame comes before it. (A VM
            // that exits in between just closes the link.)
            match mgr.network_link(scope, &slug) {
                Ok(link) => {
                    finish(ok(()))?;
                    link.attach(stream)
                }
                Err(e) => finish(Err(e)),
            }
        }
        Request::Shutdown => {
            say("Stopping all VMs and exiting");
            shutdown(mgr, sock, || {
                let _ = finish(ok(()));
            })
        }
        Request::RegisterSandbox { registration } => {
            finish(sandboxes.register(registration).and_then(ok))
        }
        Request::List => finish(mgr.list(scope).and_then(ok)),
        Request::ListImages => finish(crate::vmimage::summaries(mgr.dirs()).and_then(ok)),
        Request::Status => finish(ok(Status {
            pid: std::process::id(),
            build: daemon_build().into(),
            running_vms: mgr.running_names(),
        })),
        Request::Create {
            image,
            slug,
            ssh_key,
            options,
        } => finish(
            mgr.create(scope, &image, &slug, &ssh_key, &options, &say)
                .and_then(ok),
        ),
        Request::Set {
            slug,
            memory_mib,
            cpus,
        } => finish(mgr.set(scope, &slug, memory_mib, cpus, &say).and_then(ok)),
        Request::Start { slug } => finish(mgr.start(scope, &slug, &say).and_then(ok)),
        Request::Stop { slug } => finish(mgr.stop(scope, &slug, &say).and_then(ok)),
        Request::Restart { slug } => finish(mgr.restart(scope, &slug, &say).and_then(ok)),
        Request::Delete { slug } => finish(mgr.delete(scope, &slug, &say).and_then(ok)),
    }
}

/// Where replies go.
struct Out {
    conn: Conn,
    /// The final reply has been sent.
    done: bool,
}

impl Out {
    fn send(&mut self, reply: &Reply, last: bool) -> Result<()> {
        if self.done {
            anyhow::bail!("already finished");
        }
        self.done = last;
        write_line(&mut self.conn, reply)
    }
}

/// Copy between the client (including anything already buffered from it)
/// and the VM until both directions are done.
fn splice(mut client: BufReader<Conn>, vm: UnixStream) -> Result<()> {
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
