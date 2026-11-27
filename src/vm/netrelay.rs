//! Relays a VM's network frames between the VM's end of a socketpair and
//! gvproxy.
//!
//! The VM's side is kept for its whole life (krunkit can't reconnect). The
//! gvproxy side can come and go: if gvproxy dies it is restarted, and
//! frames are dropped while there's none, which the guest sees as a lossy
//! link. Both sides use qemu's framing (a 4-byte big-endian length, then
//! the frame), and only whole frames are forwarded, so a new gvproxy
//! starts at a frame boundary.
//!
//! For a host VM, gvproxy runs on the host, launched here ([`start`]). A
//! sandbox's VM is networked through a gvproxy in the sandbox ([`start_attached`]):
//! the sandbox's network agent connects to the daemon, and each connection
//! is handed to the relay ([`Link::attach`]), replacing the previous one.
//! On that link both ends send heartbeats, since a close on one side
//! doesn't always reach the other through OpenShell.

use std::io::{BufReader, Write};
use std::net::{Shutdown, TcpStream};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::Child;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::Result;

use super::gvproxy;
use crate::daemon::log;
use crate::daemon::protocol::{
    HEARTBEAT, HEARTBEAT_INTERVAL, LINK_TIMEOUT, is_heartbeat, read_frame,
};
/// Wait at least this long between gvproxy restarts.
const RESTART_INTERVAL: Duration = Duration::from_secs(1);
/// Read in big chunks: a frame is two reads (length, then data), and
/// small frames are common.
const READ_BUFFER: usize = 256 * 1024;

/// What's needed to start gvproxy (again).
pub struct Gvproxy {
    pub exe: PathBuf,
    pub runtime: PathBuf,
    pub log: PathBuf,
    pub mac: String,
}

impl Gvproxy {
    pub fn launch(&self) -> Result<(Child, UnixStream)> {
        gvproxy::launch(&self.exe, &self.runtime, &self.log, &self.mac)
    }
}

/// Start relaying between `vm` and gvproxy (already started, connected by
/// `net`). The returned thread finishes after the VM's side closes (the
/// VM exited) and gvproxy has been stopped.
pub fn start(
    name: String,
    vm: UnixStream,
    gvproxy: Gvproxy,
    child: Child,
    net: UnixStream,
) -> Result<JoinHandle<()>> {
    let vm_gone = Arc::new(AtomicBool::new(false));
    // Where frames from the VM go: the current gvproxy, if any.
    let to_gvproxy: Arc<Mutex<Option<UnixStream>>> = Arc::new(Mutex::new(None));

    let from_vm = {
        let mut vm = BufReader::with_capacity(READ_BUFFER, vm.try_clone()?);
        let to_gvproxy = to_gvproxy.clone();
        let vm_gone = vm_gone.clone();
        let name = name.clone();
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            loop {
                match read_frame(&mut vm, &mut buf) {
                    Ok(true) => {}
                    Ok(false) => break,
                    Err(e) => {
                        log!("{name}: reading from the VM: {e}");
                        break;
                    }
                }
                let mut guard = to_gvproxy.lock().unwrap();
                if let Some(stream) = guard.as_mut()
                    && stream.write_all(&buf).is_err()
                {
                    // gvproxy went away; the other thread restarts it.
                    *guard = None;
                }
            }
            vm_gone.store(true, Ordering::SeqCst);
            // Wake the other thread if it is reading from gvproxy.
            if let Some(stream) = to_gvproxy.lock().unwrap().take() {
                let _ = stream.shutdown(Shutdown::Both);
            }
        })
    };

    Ok(std::thread::spawn(move || {
        let mut vm = vm;
        let mut session = Some((child, net));
        let mut last_start = Instant::now();
        let mut buf = Vec::new();
        while !vm_gone.load(Ordering::SeqCst) {
            let (mut child, net) = match session.take() {
                Some(s) => s,
                None => {
                    let wait = RESTART_INTERVAL.saturating_sub(last_start.elapsed());
                    std::thread::sleep(wait);
                    if vm_gone.load(Ordering::SeqCst) {
                        break;
                    }
                    last_start = Instant::now();
                    match gvproxy.launch() {
                        Ok(s) => {
                            log!("{name}: restarted gvproxy (pid {})", s.0.id());
                            s
                        }
                        Err(e) => {
                            log!("{name}: can't restart gvproxy: {e:#}");
                            continue;
                        }
                    }
                }
            };
            match net.try_clone() {
                Ok(s) => *to_gvproxy.lock().unwrap() = Some(s),
                Err(e) => log!("{name}: {e}"),
            }
            // The VM may have gone while we weren't watching.
            if vm_gone.load(Ordering::SeqCst) {
                let _ = net.shutdown(Shutdown::Both);
            }
            let mut reader = BufReader::with_capacity(READ_BUFFER, &net);
            loop {
                match read_frame(&mut reader, &mut buf) {
                    Ok(true) => {
                        if vm.write_all(&buf).is_err() {
                            break; // the VM is gone
                        }
                    }
                    Ok(false) => break,
                    Err(e) => {
                        if !vm_gone.load(Ordering::SeqCst) {
                            log!("{name}: reading from gvproxy: {e}");
                        }
                        break;
                    }
                }
            }
            to_gvproxy.lock().unwrap().take();
            let _ = net.shutdown(Shutdown::Both);
            drop(net);
            // gvproxy exits when its VM stream closes; make sure.
            if !matches!(child.try_wait(), Ok(Some(_))) {
                std::thread::sleep(Duration::from_millis(200));
                if !matches!(child.try_wait(), Ok(Some(_))) {
                    let _ = child.kill();
                }
            }
            match child.wait() {
                Ok(status) if !vm_gone.load(Ordering::SeqCst) => {
                    log!("{name}: gvproxy exited ({status})");
                }
                _ => {}
            }
        }
        let _ = vm.shutdown(Shutdown::Both);
        let _ = from_vm.join();
    }))
}

/// A sandbox VM's link to the gvproxy in its sandbox: the current
/// connection from the sandbox's network agent, if any.
pub struct Link {
    current: Mutex<Option<(u64, TcpStream)>>,
    next_id: Mutex<u64>,
    cond: Condvar,
    vm_gone: AtomicBool,
}

impl Link {
    pub fn new() -> Arc<Link> {
        Arc::new(Link {
            current: Mutex::new(None),
            next_id: Mutex::new(0),
            cond: Condvar::new(),
            vm_gone: AtomicBool::new(false),
        })
    }

    /// Wait up to `timeout` for a connection; whether there is one.
    pub fn wait_attached(&self, timeout: Duration) -> bool {
        let current = self.current.lock().unwrap();
        let (current, _) = self
            .cond
            .wait_timeout_while(current, timeout, |c| c.is_none())
            .unwrap();
        current.is_some()
    }

    /// Use `stream` from now on, replacing (and closing) any previous one.
    pub fn attach(&self, stream: TcpStream) -> Result<()> {
        stream.set_write_timeout(Some(LINK_TIMEOUT))?;
        let id = {
            let mut next = self.next_id.lock().unwrap();
            *next += 1;
            *next
        };
        let mut current = self.current.lock().unwrap();
        if self.vm_gone.load(Ordering::SeqCst) {
            let _ = stream.shutdown(Shutdown::Both);
            return Ok(());
        }
        if let Some((_, old)) = current.replace((id, stream)) {
            let _ = old.shutdown(Shutdown::Both);
        }
        self.cond.notify_all();
        Ok(())
    }

    /// Write a whole frame to the current connection, dropping the
    /// connection if that fails.
    fn send(&self, frame: &[u8]) {
        let mut current = self.current.lock().unwrap();
        if let Some((_, stream)) = current.as_mut()
            && stream.write_all(frame).is_err()
        {
            let (_, stream) = current.take().unwrap();
            let _ = stream.shutdown(Shutdown::Both);
        }
    }

    /// Drop connection `id` if it's still the current one.
    fn drop_if_current(&self, id: u64) {
        let mut current = self.current.lock().unwrap();
        if current.as_ref().is_some_and(|(i, _)| *i == id) {
            let (_, stream) = current.take().unwrap();
            let _ = stream.shutdown(Shutdown::Both);
        }
    }

    /// Wait for a connection; None once the VM is gone.
    fn wait(&self) -> Option<(u64, TcpStream)> {
        let mut current = self.current.lock().unwrap();
        loop {
            if self.vm_gone.load(Ordering::SeqCst) {
                return None;
            }
            if let Some((id, stream)) = current.as_ref()
                && let Ok(clone) = stream.try_clone()
            {
                return Some((*id, clone));
            }
            current = self
                .cond
                .wait_timeout(current, Duration::from_secs(1))
                .unwrap()
                .0;
        }
    }

    fn close(&self) {
        self.vm_gone.store(true, Ordering::SeqCst);
        if let Some((_, stream)) = self.current.lock().unwrap().take() {
            let _ = stream.shutdown(Shutdown::Both);
        }
        self.cond.notify_all();
    }
}

/// Start relaying between `vm` and whatever connection from the sandbox
/// is attached to `link`. The thread finishes after the VM's side closes
/// (the VM exited), and closes the link.
pub fn start_attached(name: String, vm: UnixStream, link: Arc<Link>) -> Result<JoinHandle<()>> {
    let from_vm = {
        let mut vm = BufReader::with_capacity(READ_BUFFER, vm.try_clone()?);
        let link = link.clone();
        let name = name.clone();
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            loop {
                match read_frame(&mut vm, &mut buf) {
                    Ok(true) => link.send(&buf),
                    Ok(false) => break,
                    Err(e) => {
                        log!("{name}: reading from the VM: {e}");
                        break;
                    }
                }
            }
            link.close();
        })
    };

    {
        let link = link.clone();
        std::thread::spawn(move || {
            while !link.vm_gone.load(Ordering::SeqCst) {
                std::thread::sleep(HEARTBEAT_INTERVAL);
                link.send(&HEARTBEAT);
            }
        });
    }

    let handle = {
        let link = link.clone();
        std::thread::spawn(move || {
            let mut vm = vm;
            let mut buf = Vec::new();
            while let Some((id, stream)) = link.wait() {
                log!("{name}: network connected");
                let _ = stream.set_read_timeout(Some(LINK_TIMEOUT));
                let mut reader = BufReader::with_capacity(READ_BUFFER, stream);
                let why = loop {
                    match read_frame(&mut reader, &mut buf) {
                        Ok(true) if is_heartbeat(&buf) => {}
                        Ok(true) => {
                            if vm.write_all(&buf).is_err() {
                                break None; // the VM is gone
                            }
                        }
                        Ok(false) => break Some("closed".to_string()),
                        Err(e) => break Some(e.to_string()),
                    }
                };
                link.drop_if_current(id);
                if let Some(why) = why
                    && !link.vm_gone.load(Ordering::SeqCst)
                {
                    log!("{name}: network disconnected ({why})");
                }
            }
            let _ = vm.shutdown(Shutdown::Both);
            let _ = from_vm.join();
        })
    };
    Ok(handle)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use std::net::TcpListener;

    /// A connected pair of TCP streams.
    fn tcp_pair() -> (TcpStream, TcpStream) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let a = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (b, _) = listener.accept().unwrap();
        (a, b)
    }

    #[test]
    fn attached_relay() {
        let (vm_side, mut vm) = UnixStream::pair().unwrap();
        let link = Link::new();
        assert!(!link.wait_attached(Duration::from_millis(10)));
        let handle = start_attached("t".into(), vm_side, link.clone()).unwrap();

        // Frames from the VM with no link attached are dropped.
        vm.write_all(&[0, 0, 0, 1, b'x']).unwrap();

        let (daemon_side, mut agent) = tcp_pair();
        link.attach(daemon_side).unwrap();
        assert!(link.wait_attached(Duration::from_millis(10)));
        // agent -> VM, skipping heartbeats
        agent.write_all(&HEARTBEAT).unwrap();
        agent.write_all(&[0, 0, 0, 2, b'h', b'i']).unwrap();
        let mut got = [0u8; 6];
        vm.read_exact(&mut got).unwrap();
        assert_eq!(got, [0, 0, 0, 2, b'h', b'i']);
        // VM -> agent (possibly after a heartbeat)
        vm.write_all(&[0, 0, 0, 1, b'y']).unwrap();
        let mut buf = vec![];
        loop {
            assert!(read_frame(&mut agent, &mut buf).unwrap());
            if !is_heartbeat(&buf) {
                break;
            }
        }
        assert_eq!(buf, [0, 0, 0, 1, b'y']);

        // A new link replaces the old one, which is closed.
        let (daemon_side2, mut agent2) = tcp_pair();
        link.attach(daemon_side2).unwrap();
        let mut rest = vec![];
        let _ = agent.read_to_end(&mut rest);
        agent2.write_all(&[0, 0, 0, 1, b'z']).unwrap();
        let mut got = [0u8; 5];
        vm.read_exact(&mut got).unwrap();
        assert_eq!(got, [0, 0, 0, 1, b'z']);

        // When the VM goes away, the link is closed and the relay ends.
        drop(vm);
        handle.join().unwrap();
        let mut rest = vec![];
        let _ = agent2.read_to_end(&mut rest);
    }
}
