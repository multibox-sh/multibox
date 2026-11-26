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
//! Today gvproxy runs on the host, launched here. For attached VMs it will
//! run in the sandbox, reached through a stream that can likewise drop and
//! reconnect.

use std::io::{self, BufReader, Read, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::Child;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::Result;

use super::gvproxy;
use crate::daemon::log;

/// Larger than any frame libkrun or gvproxy sends (64 KiB plus headers).
const MAX_FRAME: usize = 1 << 20;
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

/// Read one frame (with its length prefix) into `buf`; Ok(false) at a
/// clean end of stream.
fn read_frame(r: &mut impl Read, buf: &mut Vec<u8>) -> io::Result<bool> {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames() {
        let data = [0, 0, 0, 3, b'a', b'b', b'c', 0, 0, 0, 0, 0, 0];
        let mut r = &data[..];
        let mut buf = vec![];
        assert!(read_frame(&mut r, &mut buf).unwrap());
        assert_eq!(buf, [0, 0, 0, 3, b'a', b'b', b'c']);
        assert!(read_frame(&mut r, &mut buf).unwrap());
        assert_eq!(buf, [0, 0, 0, 0]);
        let big = (MAX_FRAME as u32 + 1).to_be_bytes();
        assert!(read_frame(&mut &big[..], &mut buf).is_err());
        assert!(!read_frame(&mut &[][..], &mut buf).unwrap());
    }
}
