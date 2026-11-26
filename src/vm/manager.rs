//! The daemon's VM manager: owns every running VM as a child process.
//!
//! Operations on one VM are serialized by a per-VM lock. Each running VM
//! has a reaper thread that waits for its process to exit and then forgets the
//! VM, so the table of running VMs is always the truth.

use std::collections::HashMap;
use std::fs;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use rustix::process::Pid;

use super::{
    Backend, ISO, VmRecord, cloudinit, machine, random_mac, record, records, ssh_proxy,
    validate_slug, write_record,
};
use crate::config::Config;
use crate::daemon::log;
use crate::daemon::protocol::{Created, VmInfo};
use crate::paths::{Dirs, now};
use crate::vmimage;

/// Progress for the user, sent to the client.
pub type Say<'a> = &'a (dyn Fn(&str) + Sync);

/// How long [`Manager::connect`] waits for a (possibly just started) VM to
/// accept a connection.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(120);
const POLL: Duration = Duration::from_secs(1);

struct RunningVm {
    pid: u32,
    stopper: machine::Stopper,
    exited: Mutex<bool>,
    cond: Condvar,
}

impl RunningVm {
    /// Wait up to `timeout` for the VM process to have exited and been cleaned up.
    fn wait(&self, timeout: Duration) -> bool {
        let guard = self.exited.lock().unwrap();
        let (guard, _) = self
            .cond
            .wait_timeout_while(guard, timeout, |exited| !*exited)
            .unwrap();
        *guard
    }

    fn mark_exited(&self) {
        *self.exited.lock().unwrap() = true;
        self.cond.notify_all();
    }
}

pub struct Manager {
    dirs: Dirs,
    ops: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    running: Mutex<HashMap<String, Arc<RunningVm>>>,
    shutting_down: AtomicBool,
}

impl Manager {
    pub fn new(dirs: Dirs) -> Arc<Manager> {
        Arc::new(Manager {
            dirs,
            ops: Mutex::default(),
            running: Mutex::default(),
            shutting_down: AtomicBool::new(false),
        })
    }

    /// The lock serializing operations on VM `slug`.
    fn op_lock(&self, slug: &str) -> Arc<Mutex<()>> {
        self.ops
            .lock()
            .unwrap()
            .entry(slug.to_string())
            .or_default()
            .clone()
    }

    fn running(&self, slug: &str) -> Option<Arc<RunningVm>> {
        self.running.lock().unwrap().get(slug).cloned()
    }

    pub fn running_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.running.lock().unwrap().keys().cloned().collect();
        names.sort();
        names
    }

    /// Stop VMs left running by an earlier daemon that crashed.
    pub fn stop_orphans(&self) -> Result<()> {
        let recs = records(&self.dirs)?;
        std::thread::scope(|s| {
            for rec in &recs {
                s.spawn(|| machine::stop_orphan(&self.dirs, rec));
            }
        });
        Ok(())
    }

    pub fn list(&self) -> Result<Vec<VmInfo>> {
        Ok(records(&self.dirs)?
            .into_iter()
            .map(|rec| {
                let running = self.running(&rec.slug).is_some();
                VmInfo {
                    address: running.then(|| format!("{}.{}", rec.slug, ssh_proxy::DOMAIN)),
                    state: if running { "running" } else { "stopped" }.into(),
                    slug: rec.slug,
                }
            })
            .collect())
    }

    pub fn create(
        self: &Arc<Self>,
        image_name: &str,
        slug: &str,
        ssh_key: &str,
        say: Say,
    ) -> Result<Created> {
        validate_slug(slug)?;
        let lock = self.op_lock(slug);
        let _guard = lock.lock().unwrap();
        let dirs = &self.dirs;
        let dir = dirs.vm(slug);
        if dir.exists() {
            bail!("VM '{slug}' already exists");
        }
        let config = Config::load(dirs)?;
        let image_config = config
            .vmimage(image_name)
            .with_context(|| format!("No image '{image_name}' (see 'mbox vmimage list')"))?;
        if image_config.os != "rhel" {
            bail!(
                "Image '{image_name}' has unsupported OS '{}'",
                image_config.os
            );
        }
        let image = vmimage::current_file(dirs, image_name)?.with_context(|| {
            format!("Image '{image_name}' has no file; add one with 'mbox vmimage update'")
        })?;
        let rhel = cloudinit::Rhel {
            org_id: config.require("rhel.org_id")?,
            activation_key: config.require("rhel.activation_key")?,
        };
        let backend = Backend::for_new_vm(&config)?;
        backend.check_prerequisites()?;

        let rec = VmRecord {
            slug: slug.into(),
            image_name: image_name.into(),
            image,
            backend,
            mac: Some(random_mac()?),
            created: now(),
            provisioned: false,
        };
        fs::create_dir_all(&dir).with_context(|| format!("Can't create {}", dir.display()))?;
        write_record(dirs, &rec)?;

        say("Creating disk...");
        let result = cloudinit::make_iso(
            &dir.join(ISO),
            &cloudinit::meta_data(slug),
            &cloudinit::user_data(slug, ssh_key, Some(&rhel)),
        )
        .and_then(|()| backend.create_disk(dirs, &rec, say))
        .and_then(|()| self.launch(&rec, say));
        if let Err(e) = result {
            bail!("{e:#}\nClean up with: mbox vm delete {slug}");
        }

        say(&format!(
            "VM '{slug}' is booting; cloud-init may take a minute to finish."
        ));
        Ok(Created {
            hostname: format!("{slug}.{}", ssh_proxy::DOMAIN),
        })
    }

    /// Start the VM; the caller holds its op lock.
    fn launch(self: &Arc<Self>, rec: &VmRecord, say: Say) -> Result<()> {
        if self.shutting_down.load(Ordering::SeqCst) {
            bail!("The daemon is shutting down");
        }
        let machine::Launched {
            mut child,
            relay,
            stopper,
        } = machine::launch(&self.dirs, rec)?;
        let vm = Arc::new(RunningVm {
            pid: child.id(),
            stopper,
            exited: Mutex::new(false),
            cond: Condvar::new(),
        });
        self.running
            .lock()
            .unwrap()
            .insert(rec.slug.clone(), vm.clone());
        say(&format!(
            "Started VM '{}' ({} pid {})",
            rec.slug, rec.backend, vm.pid
        ));

        let mgr = self.clone();
        let rec = rec.clone();
        std::thread::spawn(move || {
            let status = child.wait();
            // The relay finishes once the VM's side of the network closes,
            // after stopping gvproxy.
            let _ = relay.join();
            machine::clear_running(&mgr.dirs, &rec);
            match status {
                Ok(status) => log!("{}: {} exited ({status})", rec.slug, rec.backend),
                Err(e) => log!("{}: waiting for {}: {e}", rec.slug, rec.backend),
            }
            {
                let mut running = mgr.running.lock().unwrap();
                if running.get(&rec.slug).is_some_and(|v| Arc::ptr_eq(v, &vm)) {
                    running.remove(&rec.slug);
                }
            }
            vm.mark_exited();
        });
        Ok(())
    }

    pub fn start(self: &Arc<Self>, slug: &str, say: Say) -> Result<()> {
        let rec = record(&self.dirs, slug)?;
        let lock = self.op_lock(slug);
        let _guard = lock.lock().unwrap();
        self.start_locked(&rec, say)
    }

    fn start_locked(self: &Arc<Self>, rec: &VmRecord, say: Say) -> Result<()> {
        if let Some(vm) = self.running(&rec.slug) {
            say(&format!(
                "VM '{}' is already running ({} pid {})",
                rec.slug, rec.backend, vm.pid
            ));
            return Ok(());
        }
        rec.backend.check_prerequisites()?;
        self.launch(rec, say)
    }

    pub fn stop(&self, slug: &str, say: Say) -> Result<()> {
        record(&self.dirs, slug)?;
        let lock = self.op_lock(slug);
        let _guard = lock.lock().unwrap();
        self.stop_locked(slug, say);
        Ok(())
    }

    fn stop_locked(&self, slug: &str, say: Say) {
        match self.running(slug) {
            Some(vm) => {
                say(&format!("Stopping VM '{slug}'..."));
                stop_vm(slug, &vm);
                say(&format!("Stopped VM '{slug}'"));
            }
            None => say(&format!("VM '{slug}' is not running")),
        }
    }

    pub fn restart(self: &Arc<Self>, slug: &str, say: Say) -> Result<()> {
        let rec = record(&self.dirs, slug)?;
        let lock = self.op_lock(slug);
        let _guard = lock.lock().unwrap();
        self.stop_locked(slug, say);
        self.start_locked(&rec, say)
    }

    pub fn delete(&self, slug: &str, say: Say) -> Result<()> {
        let lock = self.op_lock(slug);
        let _guard = lock.lock().unwrap();
        let dir = self.dirs.vm(slug);
        if !dir.exists() {
            bail!("No VM '{slug}'");
        }
        // A directory without a record is left over from a create that
        // failed before anything was started.
        if dir.join(super::RECORD).exists() {
            record(&self.dirs, slug)?;
            if let Some(vm) = self.running(slug) {
                say(&format!("Stopping VM '{slug}'..."));
                stop_vm(slug, &vm);
            }
        }
        fs::remove_dir_all(&dir).with_context(|| format!("Can't remove {}", dir.display()))?;
        let _ = fs::remove_dir_all(self.dirs.runtime.join("vms").join(slug));
        say(&format!("Deleted VM '{slug}'"));
        vmimage::prune(&self.dirs, &Config::load(&self.dirs)?)
    }

    /// A stream to `port` on the VM, starting the VM if needed.
    pub fn connect(self: &Arc<Self>, slug: &str, port: u16, say: Say) -> Result<UnixStream> {
        let rec = record(&self.dirs, slug)?;
        {
            let lock = self.op_lock(slug);
            let _guard = lock.lock().unwrap();
            if self.running(slug).is_none() {
                self.start_locked(&rec, say)?;
            }
        }
        let deadline = Instant::now() + CONNECT_TIMEOUT;
        loop {
            if self.running(slug).is_none() {
                bail!("VM '{slug}' stopped");
            }
            match machine::connect(&self.dirs, &rec, port)? {
                Ok(stream) => return Ok(stream),
                // Expected while the VM is booting.
                Err(e) if Instant::now() >= deadline => {
                    bail!("Can't connect to VM '{slug}': {e}")
                }
                Err(_) => std::thread::sleep(POLL),
            }
        }
    }

    /// Stop every VM (in parallel), and refuse to start any more.
    pub fn shutdown(&self) {
        self.shutting_down.store(true, Ordering::SeqCst);
        let vms: Vec<(String, Arc<RunningVm>)> = self
            .running
            .lock()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        std::thread::scope(|s| {
            for (slug, vm) in &vms {
                s.spawn(move || {
                    log!("{slug}: stopping");
                    stop_vm(slug, vm);
                });
            }
        });
    }
}

/// REST Stop, then SIGKILL if the guest doesn't shut down in time (SIGTERM
/// is a hard kill for krunkit). Returns once the VM is cleaned up.
fn stop_vm(slug: &str, vm: &RunningVm) {
    let requested = match vm.stopper.request_stop() {
        Ok(()) => true,
        Err(e) => {
            log!("{slug}: can't request a shutdown: {e:#}");
            false
        }
    };
    if !(requested && vm.wait(machine::STOP_TIMEOUT)) {
        log!("{slug}: didn't shut down; killing it");
        // The VM process is our child and isn't reaped until the reaper's wait
        // returns, so the pid can't have been reused.
        if let Some(pid) = Pid::from_raw(vm.pid as i32) {
            let _ = rustix::process::kill_process(pid, rustix::process::Signal::KILL);
        }
        vm.wait(Duration::from_secs(10));
    }
}
