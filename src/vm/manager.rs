//! The daemon's VM manager: owns every running VM as a child process.
//!
//! Operations on one VM are serialized by a per-VM lock. Each running VM
//! has a reaper thread that waits for its process to exit and then forgets the
//! VM, so the table of running VMs is always the truth.

use std::collections::HashMap;
use std::fs;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use rustix::process::Pid;

use super::{
    Backend, DEFAULT_CPUS, DEFAULT_MEMORY_MIB, ISO, Owner, VmRecord, attach, check_resources,
    cloudinit, find_record, machine, netrelay, random_mac, records, ssh_proxy, validate_key,
    validate_slug, vm_keys, write_record,
};
use crate::config::Config;
use crate::daemon::log;
use crate::daemon::protocol::{Created, NetVm, VmInfo, VmOptions, WATCH_INTERVAL, format_mib};
use crate::openshell;
use crate::paths::{Dirs, now};
use crate::sandbox::{Sandbox, table::SandboxTable};
use crate::vmimage;

/// Progress for the user, sent to the client.
pub type Say<'a> = &'a (dyn Fn(&str) + Sync);

/// How long to wait for a sandbox's network agent to connect a VM's
/// network before starting the VM (it boots and runs cloud-init right
/// away, and needs the network for that).
const NETWORK_WAIT: Duration = Duration::from_secs(30);

/// How long [`Manager::connect`] waits for a (possibly just started) VM to
/// accept a connection.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(120);
const POLL: Duration = Duration::from_secs(1);

struct RunningVm {
    pid: u32,
    stopper: machine::Stopper,
    /// The owning sandbox's id, for its memory quota.
    owner_id: Option<String>,
    /// The memory it was started with.
    memory_mib: u64,
    /// For a sandbox's VM, where its network connection from the sandbox goes.
    link: Option<Arc<netrelay::Link>>,
    mac: String,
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

/// Who is asking: the host user (any VM, by key), or a sandbox (only its
/// own VMs, by their names within the sandbox).
#[derive(Clone, Debug)]
pub enum Scope {
    Host,
    Sandbox(Sandbox),
}

impl Scope {
    /// The key (directory name) of the VM the caller calls `name`.
    fn key(&self, name: &str) -> Result<String> {
        match self {
            Scope::Host => {
                validate_key(name)?;
                Ok(name.into())
            }
            Scope::Sandbox(sandbox) => {
                validate_slug(name)?;
                let key = format!("{name}.{}", sandbox.name);
                validate_key(&key)?;
                Ok(key)
            }
        }
    }

    fn owns(&self, rec: &VmRecord) -> bool {
        match self {
            Scope::Host => true,
            Scope::Sandbox(sandbox) => rec
                .owner
                .as_ref()
                .is_some_and(|o| o.sandbox_id == sandbox.id),
        }
    }

    /// What the caller calls the VM.
    fn name<'a>(&self, rec: &'a VmRecord) -> &'a str {
        match self {
            Scope::Host => &rec.slug,
            Scope::Sandbox(_) => rec.slug.split_once('.').map_or(&rec.slug, |(n, _)| n),
        }
    }
}

/// Per-sandbox limits, from `sandbox_vms.*` in multibox.toml, overridden
/// for a repository's sandboxes by `repos.<repo>.sandbox_vms.*`.
#[derive(Debug, PartialEq, Eq)]
struct Limits {
    count: u64,
    memory_mib: u64,
    disk_gib: u64,
}

impl Limits {
    fn load(config: &Config, repo: Option<&str>) -> Result<Limits> {
        let get = |key: &str, default: u64| -> Result<u64> {
            let global = config.get_u64(&format!("sandbox_vms.{key}"), default)?;
            match repo {
                Some(repo) => config.get_u64(&format!("repos.{repo}.sandbox_vms.{key}"), global),
                None => Ok(global),
            }
        };
        Ok(Limits {
            count: get("max_count", 3)?,
            memory_mib: get("max_memory_mib", 8192)?,
            disk_gib: get("max_disk_gib", 60)?,
        })
    }

    /// The limits for `owner`'s VMs.
    fn for_owner(sandboxes: &SandboxTable, config: &Config, owner: &Owner) -> Result<Limits> {
        Limits::load(config, sandboxes.repo_of(&owner.sandbox_id).as_deref())
    }
}

/// Check that a sandbox VM with `memory_mib` could ever start.
fn check_memory_limit(limits: &Limits, memory_mib: u64) -> Result<()> {
    if memory_mib > limits.memory_mib {
        bail!(
            "{} of memory is over this sandbox's limit of {} (sandbox_vms.max_memory_mib)",
            format_mib(memory_mib),
            format_mib(limits.memory_mib)
        );
    }
    Ok(())
}

/// Disk space allocated to the files in a VM's directory. (Blocks shared
/// with an image through an APFS clone are counted too, except for
/// attached images.)
fn disk_usage(dir: &Path) -> u64 {
    use std::os::unix::fs::MetadataExt;
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| !attach::is_attached_file(&e.file_name().to_string_lossy()))
        .filter_map(|e| e.metadata().ok())
        .map(|m| m.blocks() * 512)
        .sum()
}

struct PendingVm {
    owner_id: String,
    mac: String,
    link: Arc<netrelay::Link>,
}

pub struct Manager {
    sandboxes: Arc<SandboxTable>,
    dirs: Dirs,
    ops: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    running: Mutex<HashMap<String, Arc<RunningVm>>>,
    /// Sandbox VMs about to start, waiting for their network link.
    pending: Mutex<HashMap<String, PendingVm>>,
    /// Held while checking a sandbox's quota and acting on it, so that
    /// concurrent creates or starts can't both fit under it.
    quota: Mutex<()>,
    /// Bumped whenever a VM starts or exits, for [`Manager::watch`].
    generation: Mutex<u64>,
    changed: Condvar,
    shutting_down: AtomicBool,
}

impl Manager {
    pub(crate) fn new(dirs: Dirs, sandboxes: Arc<SandboxTable>) -> Arc<Manager> {
        Arc::new(Manager {
            sandboxes,
            dirs,
            ops: Mutex::default(),
            running: Mutex::default(),
            pending: Mutex::default(),
            quota: Mutex::default(),
            generation: Mutex::new(0),
            changed: Condvar::new(),
            shutting_down: AtomicBool::new(false),
        })
    }

    pub fn dirs(&self) -> &Dirs {
        &self.dirs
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

    /// The record of the VM the caller calls `name`, if it's theirs.
    fn resolve(&self, scope: &Scope, name: &str) -> Result<VmRecord> {
        match find_record(&self.dirs, &scope.key(name)?)? {
            Some(rec) if scope.owns(&rec) => Ok(rec),
            _ => bail!("No VM '{name}'"),
        }
    }

    /// Before accepting requests, stop old hypervisors and remove partial
    /// VM directories. The sandbox poll handles VMs with owned records.
    pub(crate) fn startup(&self) -> Result<()> {
        let mut recs = Vec::new();
        let mut leftovers = Vec::new();
        for slug in vm_keys(&self.dirs)? {
            match find_record(&self.dirs, &slug) {
                Ok(Some(rec)) => recs.push(rec),
                Ok(None) => leftovers.push(slug),
                Err(e) => log!("{slug}: {e:#}"),
            }
        }
        std::thread::scope(|s| {
            for rec in &recs {
                s.spawn(|| machine::stop_orphan(&self.dirs, rec));
            }
        });
        for slug in leftovers {
            log!("{slug}: deleting leftover VM directory");
            self.delete_locked(&slug)?;
        }
        Ok(())
    }

    pub fn list(&self, scope: &Scope) -> Result<Vec<VmInfo>> {
        Ok(records(&self.dirs)?
            .into_iter()
            .filter(|rec| scope.owns(rec))
            .map(|rec| {
                let running = self.running(&rec.slug).is_some();
                let name = scope.name(&rec).to_string();
                // The host can't connect to a sandbox's VMs.
                let reachable = running && !(matches!(scope, Scope::Host) && rec.owner.is_some());
                VmInfo {
                    address: reachable.then(|| format!("{name}.{}", ssh_proxy::DOMAIN)),
                    state: if running { "running" } else { "stopped" }.into(),
                    slug: name,
                }
            })
            .collect())
    }

    pub fn create(
        self: &Arc<Self>,
        scope: &Scope,
        image_name: &str,
        name: &str,
        ssh_key: &str,
        options: &VmOptions,
        say: Say,
    ) -> Result<Created> {
        // Host VMs can't have keys that look like a sandbox's VM.
        validate_slug(name)?;
        let slug = &scope.key(name)?;
        let lock = self.op_lock(slug);
        let _guard = lock.lock().unwrap();
        let dirs = &self.dirs;
        let dir = dirs.vm(slug);
        if dir.exists() {
            if matches!(scope, Scope::Host) {
                bail!("VM '{name}' already exists");
            }
            if let Some(rec) = find_record(dirs, slug)? {
                if scope.owns(&rec) || rec.owner.is_none() {
                    bail!("VM '{name}' already exists");
                }
                if rec
                    .owner
                    .is_some_and(|o| self.sandboxes.is_active(&o.sandbox_id))
                {
                    bail!("VM '{name}' is awaiting cleanup of another sandbox with the same name");
                }
            }
            self.delete_locked(slug)?;
        }
        let config = Config::load(dirs)?;
        let image_config = config
            .vmimage(image_name)
            .with_context(|| format!("No image '{image_name}' (see 'mbox vmimage list')"))?;
        let os = match image_config.os.as_str() {
            "rhel" => cloudinit::Os::Rhel(cloudinit::Rhel {
                org_id: config.require("rhel.org_id")?,
                activation_key: config.require("rhel.activation_key")?,
            }),
            "fedora" => cloudinit::Os::Fedora {
                mirror: cloudinit::fedora_mirror(&config)?,
            },
            other => bail!("Image '{image_name}' has unsupported OS '{other}'"),
        };
        let image = vmimage::current_file(dirs, image_name)?.with_context(|| {
            format!("Image '{image_name}' has no file; add one with 'mbox vmimage update'")
        })?;
        let backend = Backend::for_new_vm(&config)?;
        backend.check_prerequisites()?;
        let memory_mib = options.memory_mib.unwrap_or(DEFAULT_MEMORY_MIB);
        let cpus = options.cpus.unwrap_or(DEFAULT_CPUS);
        check_resources(memory_mib, cpus)?;
        if let Scope::Sandbox(sandbox) = scope {
            let repo = self.sandboxes.repo_of(&sandbox.id);
            check_memory_limit(&Limits::load(&config, repo.as_deref())?, memory_mib)?;
        }
        if options.nested {
            backend.check_nested()?;
        }
        let attached = attach::resolve(dirs, &options.attach_images)?;
        let disk_size = options.disk_mib.map(|mib| mib << 20);
        if let Some(size) = disk_size {
            let image_size = vmimage::virtual_size(dirs, &image)?;
            if size < image_size {
                bail!(
                    "The disk can't be smaller than the image, which is {}",
                    format_mib(image_size.div_ceil(1 << 20))
                );
            }
        }

        let owner = match scope {
            Scope::Host => None,
            Scope::Sandbox(sandbox) => Some(Owner {
                sandbox_id: sandbox.id.clone(),
                sandbox_name: sandbox.name.clone(),
            }),
        };
        let rec = VmRecord {
            slug: slug.clone(),
            image_name: image_name.into(),
            image,
            backend,
            mac: Some(random_mac()?),
            created: now(),
            provisioned: false,
            owner,
            memory_mib,
            cpus,
            nested: options.nested,
            attached,
        };
        {
            // The new record counts towards the quota from here on.
            let _quota = self.quota.lock().unwrap();
            if let Some(owner) = &rec.owner {
                self.check_create_quota(&config, owner)?;
            }
            self.save_record(&rec)?;
        }

        say("Creating disk...");
        let result = cloudinit::make_iso(
            &dir.join(ISO),
            &cloudinit::meta_data(name),
            &cloudinit::user_data(name, ssh_key, &os),
        )
        .and_then(|()| backend.create_disk(dirs, &rec, disk_size, say))
        .and_then(|()| attach::create_files(dirs, &rec))
        .and_then(|()| self.launch(&rec, say));
        if let Err(e) = result {
            bail!("{e:#}\nClean up with: mbox vm delete {name}");
        }

        say(&format!(
            "VM '{name}' is booting; cloud-init may take a minute to finish."
        ));
        Ok(Created {
            hostname: format!("{name}.{}", ssh_proxy::DOMAIN),
        })
    }

    /// Write the VM record under its operation lock. For sandbox VMs the
    /// first write also reserves quota and pins the image during provisioning.
    fn save_record(&self, rec: &VmRecord) -> Result<()> {
        let save = || write_record(&self.dirs, rec);
        match &rec.owner {
            Some(owner) => self.sandboxes.publish(&owner.sandbox_id, save),
            None => save(),
        }
    }

    /// Check that `owner` may create another VM; the caller holds the quota lock.
    fn check_create_quota(&self, config: &Config, owner: &Owner) -> Result<()> {
        let limits = Limits::for_owner(&self.sandboxes, config, owner)?;
        let owned: Vec<VmRecord> = records(&self.dirs)?
            .into_iter()
            .filter(|r| {
                r.owner
                    .as_ref()
                    .is_some_and(|o| o.sandbox_id == owner.sandbox_id)
            })
            .collect();
        if owned.len() as u64 >= limits.count {
            bail!(
                "This sandbox already has {} VMs, its limit (sandbox_vms.max_count)",
                owned.len()
            );
        }
        let used: u64 = owned.iter().map(|r| disk_usage(&r.dir(&self.dirs))).sum();
        if used >= limits.disk_gib << 30 {
            bail!(
                "This sandbox's VMs use {:.1} GiB of disk, over its limit of {} GiB \
                 (sandbox_vms.max_disk_gib); delete a VM first",
                used as f64 / (1u64 << 30) as f64,
                limits.disk_gib
            );
        }
        Ok(())
    }

    /// Check that `owner` may start a VM with `memory_mib`; the caller
    /// holds the quota lock.
    fn check_start_quota(&self, owner: &Owner, memory_mib: u64) -> Result<()> {
        let limits = Limits::for_owner(&self.sandboxes, &Config::load(&self.dirs)?, owner)?;
        let (count, used) = self
            .running
            .lock()
            .unwrap()
            .values()
            .filter(|vm| vm.owner_id.as_deref() == Some(&owner.sandbox_id))
            .fold((0, 0), |(n, mib), vm| (n + 1, mib + vm.memory_mib));
        if used + memory_mib > limits.memory_mib {
            bail!(
                "Starting this VM ({}) would take this sandbox over its memory limit \
                 of {} (sandbox_vms.max_memory_mib); {count} VMs using {} are running",
                format_mib(memory_mib),
                format_mib(limits.memory_mib),
                format_mib(used)
            );
        }
        Ok(())
    }

    /// Change a VM's memory or CPUs, for its next start. Returns whether
    /// it's running (so the change is still to come).
    pub fn set(
        &self,
        scope: &Scope,
        name: &str,
        memory_mib: Option<u64>,
        cpus: Option<u32>,
        say: Say,
    ) -> Result<bool> {
        let lock = self.op_lock(&scope.key(name)?);
        let _guard = lock.lock().unwrap();
        let mut rec = self.resolve(scope, name)?;
        let memory_mib = memory_mib.unwrap_or(rec.memory_mib);
        let cpus = cpus.unwrap_or(rec.cpus);
        check_resources(memory_mib, cpus)?;
        if let Some(owner) = &rec.owner {
            let limits = Limits::for_owner(&self.sandboxes, &Config::load(&self.dirs)?, owner)?;
            check_memory_limit(&limits, memory_mib)?;
        }
        rec.memory_mib = memory_mib;
        rec.cpus = cpus;
        self.save_record(&rec)?;
        let running = self.running(&rec.slug).is_some();
        let settings = format!("{} of memory and {cpus} CPUs", format_mib(memory_mib));
        say(&if running {
            format!("VM '{name}' will have {settings} once it's restarted")
        } else {
            format!("VM '{name}' will have {settings}")
        });
        Ok(running)
    }

    /// Start the VM; the caller holds its op lock.
    fn launch(self: &Arc<Self>, rec: &VmRecord, say: Say) -> Result<()> {
        if self.shutting_down.load(Ordering::SeqCst) {
            bail!("The daemon is shutting down");
        }
        // An orphan the startup pass missed would hold the disk, and be
        // forgotten as its running.json is overwritten.
        machine::stop_orphan(&self.dirs, rec);
        let link = match &rec.owner {
            Some(owner) => Some(self.wait_for_network(rec, owner, say)?),
            None => None,
        };
        let mut rec = rec.clone();
        if !rec.provisioned && machine::finished_first_boot(&self.dirs, &rec) {
            rec.provisioned = true;
            self.save_record(&rec)?;
        }
        let (mut child, relay, vm) = {
            let _quota = rec.owner.as_ref().map(|_| self.quota.lock().unwrap());
            if let Some(owner) = &rec.owner {
                self.check_start_quota(owner, rec.memory_mib)?;
            }
            let machine::Launched {
                mut child,
                relay,
                stopper,
                link,
            } = machine::launch(&self.dirs, &rec, link)?;
            let vm = Arc::new(RunningVm {
                pid: child.id(),
                stopper,
                owner_id: rec.owner.as_ref().map(|o| o.sandbox_id.clone()),
                memory_mib: rec.memory_mib,
                link,
                mac: rec.mac.clone().unwrap_or_default(),
                exited: Mutex::new(false),
                cond: Condvar::new(),
            });
            let publish = || {
                self.running
                    .lock()
                    .unwrap()
                    .insert(rec.slug.clone(), vm.clone());
                Ok(())
            };
            if let Some(owner) = &rec.owner {
                if let Err(e) = self.sandboxes.publish(&owner.sandbox_id, publish) {
                    // Launch ran outside the table lock. We still own this
                    // child and its relay, and no reaper has taken them.
                    child.kill().context("Can't stop the unpublished VM")?;
                    child.wait().context("Can't reap the unpublished VM")?;
                    let _ = relay.join();
                    machine::clear_running(&self.dirs, &rec);
                    return Err(e);
                }
            } else {
                publish()?;
            }
            self.notify();
            (child, relay, vm)
        };
        say(&format!("Started VM ({} pid {})", rec.backend, vm.pid));

        let mgr = self.clone();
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
            mgr.notify();
            vm.mark_exited();
        });
        Ok(())
    }

    pub fn start(self: &Arc<Self>, scope: &Scope, name: &str, say: Say) -> Result<()> {
        let lock = self.op_lock(&scope.key(name)?);
        let _guard = lock.lock().unwrap();
        let rec = self.resolve(scope, name)?;
        self.start_locked(&rec, name, say)
    }

    fn start_locked(self: &Arc<Self>, rec: &VmRecord, name: &str, say: Say) -> Result<()> {
        if let Some(vm) = self.running(&rec.slug) {
            say(&format!(
                "VM '{name}' is already running ({} pid {})",
                rec.backend, vm.pid
            ));
            return Ok(());
        }
        rec.backend.check_prerequisites()?;
        self.launch(rec, say)
    }

    pub fn stop(&self, scope: &Scope, name: &str, say: Say) -> Result<()> {
        let lock = self.op_lock(&scope.key(name)?);
        let _guard = lock.lock().unwrap();
        let rec = self.resolve(scope, name)?;
        self.stop_locked(&rec.slug, name, say);
        Ok(())
    }

    fn stop_locked(&self, slug: &str, name: &str, say: Say) {
        match self.running(slug) {
            Some(vm) => {
                say(&format!("Stopping VM '{name}'..."));
                stop_vm(slug, &vm);
                say(&format!("Stopped VM '{name}'"));
            }
            None => say(&format!("VM '{name}' is not running")),
        }
    }

    pub fn restart(self: &Arc<Self>, scope: &Scope, name: &str, say: Say) -> Result<()> {
        let lock = self.op_lock(&scope.key(name)?);
        let _guard = lock.lock().unwrap();
        let rec = self.resolve(scope, name)?;
        self.stop_locked(&rec.slug, name, say);
        self.start_locked(&rec, name, say)
    }

    pub fn delete(&self, scope: &Scope, name: &str, say: Say) -> Result<()> {
        let slug = &scope.key(name)?;
        let lock = self.op_lock(slug);
        let _guard = lock.lock().unwrap();
        let dir = self.dirs.vm(slug);
        let exists = match scope {
            Scope::Host => dir.exists(),
            Scope::Sandbox(_) => self.resolve(scope, name).is_ok(),
        };
        if !exists {
            bail!("No VM '{name}'");
        }
        if self.running(slug).is_some() {
            say(&format!("Stopping VM '{name}'..."));
        }
        self.delete_locked(slug)?;
        say(&format!("Deleted VM '{name}'"));
        Ok(())
    }

    /// Stop and delete VM `slug`. The caller holds its operation lock,
    /// or runs at startup before requests are accepted.
    fn delete_locked(&self, slug: &str) -> Result<()> {
        if let Some(vm) = self.running(slug) {
            stop_vm(slug, &vm);
            ensure!(self.running(slug).is_none(), "VM '{slug}' is still running");
        }
        // Keep the VM discoverable for a retry until its sockets are gone.
        let runtime = self.dirs.runtime.join("vms").join(slug);
        match fs::remove_dir_all(&runtime) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e).with_context(|| format!("Can't remove {}", runtime.display())),
        }
        let dir = self.dirs.vm(slug);
        fs::remove_dir_all(&dir).with_context(|| format!("Can't remove {}", dir.display()))?;
        vmimage::prune(&self.dirs, &Config::load(&self.dirs)?)
    }

    /// A stream to `port` on the VM, starting the VM if needed.
    pub fn connect(
        self: &Arc<Self>,
        scope: &Scope,
        name: &str,
        port: u16,
        say: Say,
    ) -> Result<UnixStream> {
        let rec = self.resolve(scope, name)?;
        if rec.owner.is_some() {
            // Its gvproxy is in the sandbox, so the daemon has no path to
            // it; the sandbox connects through its own gvproxy.
            bail!("VM '{name}' belongs to a sandbox; connect to it from inside the sandbox");
        }
        let slug = &rec.slug;
        {
            let lock = self.op_lock(slug);
            let _guard = lock.lock().unwrap();
            if self.running(slug).is_none() {
                self.start_locked(&rec, name, say)?;
            }
        }
        let deadline = Instant::now() + CONNECT_TIMEOUT;
        loop {
            if self.running(slug).is_none() {
                bail!("VM '{name}' stopped");
            }
            match machine::connect(&self.dirs, &rec, port)? {
                Ok(stream) => return Ok(stream),
                // Expected while the VM is booting.
                Err(e) if Instant::now() >= deadline => {
                    bail!("Can't connect to VM '{name}': {e}")
                }
                Err(_) => std::thread::sleep(POLL),
            }
        }
    }

    /// Have the sandbox's network agent connect the VM's network (it sees
    /// the VM in its watch), and wait for it.
    fn wait_for_network(
        &self,
        rec: &VmRecord,
        owner: &Owner,
        say: Say,
    ) -> Result<Arc<netrelay::Link>> {
        let link = netrelay::Link::new();
        self.pending.lock().unwrap().insert(
            rec.slug.clone(),
            PendingVm {
                owner_id: owner.sandbox_id.clone(),
                mac: rec.mac.clone().unwrap_or_default(),
                link: link.clone(),
            },
        );
        self.notify();
        let attached = link.wait_attached(Duration::from_secs(2)) || {
            say("Waiting for the sandbox's network agent to connect...");
            link.wait_attached(NETWORK_WAIT)
        };
        self.pending.lock().unwrap().remove(&rec.slug);
        if !attached {
            bail!(
                "The sandbox's network agent didn't connect, so the VM wasn't started \
                 (in the sandbox, see /tmp/mbox-net/agent.log; any 'mbox vm' command \
                 there starts the agent)"
            );
        }
        Ok(link)
    }

    fn notify(&self) {
        *self.generation.lock().unwrap() += 1;
        self.changed.notify_all();
    }

    /// Send the sandbox's running VMs with `send` now, whenever they
    /// change, and at least every [`WATCH_INTERVAL`], until the owner retires or `send` fails.
    pub fn watch(&self, scope: &Scope, mut send: impl FnMut(&[NetVm]) -> Result<()>) {
        let Scope::Sandbox(sandbox) = scope else {
            return;
        };
        let local = |slug: &str| slug.split_once('.').map_or(slug, |(n, _)| n).to_string();
        let mut seen = *self.generation.lock().unwrap();
        while self.sandboxes.is_active(&sandbox.id) {
            let mut vms: Vec<NetVm> = self
                .running
                .lock()
                .unwrap()
                .iter()
                .filter(|(_, vm)| vm.owner_id.as_deref() == Some(&sandbox.id))
                .map(|(slug, vm)| NetVm {
                    slug: local(slug),
                    mac: vm.mac.clone(),
                })
                .collect();
            vms.extend(
                self.pending
                    .lock()
                    .unwrap()
                    .iter()
                    .filter(|(_, vm)| vm.owner_id == sandbox.id)
                    .map(|(slug, vm)| NetVm {
                        slug: local(slug),
                        mac: vm.mac.clone(),
                    }),
            );
            vms.sort_by(|a, b| a.slug.cmp(&b.slug));
            if send(&vms).is_err() {
                return;
            }
            let generation = self.generation.lock().unwrap();
            let (generation, _) = self
                .changed
                .wait_timeout_while(generation, WATCH_INTERVAL, |g| *g == seen)
                .unwrap();
            seen = *generation;
        }
    }

    /// The network link of the sandbox's running VM `name`.
    pub fn network_link(&self, scope: &Scope, name: &str) -> Result<Arc<netrelay::Link>> {
        let rec = self.resolve(scope, name)?;
        if let Some(pending) = self.pending.lock().unwrap().get(&rec.slug) {
            return Ok(pending.link.clone());
        }
        let Some(vm) = self.running(&rec.slug) else {
            bail!("VM '{name}' is not running");
        };
        vm.link
            .clone()
            .with_context(|| format!("VM '{name}' isn't networked through a sandbox"))
    }

    /// Delete this incarnation's VMs. A replacement may already have
    /// claimed the same key by the time we acquire its operation lock.
    pub(crate) fn sandbox_removed(&self, sandbox: &Sandbox) -> Result<()> {
        let suffix = format!(".{}", sandbox.name);
        for slug in vm_keys(&self.dirs)?
            .into_iter()
            .filter(|k| k.ends_with(&suffix))
        {
            let lock = self.op_lock(&slug);
            let _guard = lock.lock().unwrap();
            // A failed removal can leave a directory without its record.
            let remove = match find_record(&self.dirs, &slug)? {
                Some(rec) => rec.owner.is_some_and(|o| o.sandbox_id == sandbox.id),
                None => self.dirs.vm(&slug).try_exists()?,
            };
            if !remove {
                continue;
            }
            log!("{slug}: its sandbox is gone; deleting it");
            self.delete_locked(&slug)?;
        }
        Ok(())
    }

    /// Stop running VMs whose owner was observed outside Ready. A VM that
    /// starts after this scan is considered on the next successful poll.
    pub(crate) fn stop_nonready(&self, observed: &[openshell::Sandbox]) {
        let to_stop = to_stop(&self.running.lock().unwrap(), observed);
        std::thread::scope(|s| {
            for (slug, vm, phase) in &to_stop {
                s.spawn(move || {
                    let lock = self.op_lock(slug);
                    let _guard = lock.lock().unwrap();
                    // Only if it's still the same run of the VM.
                    if self.running(slug).is_some_and(|v| Arc::ptr_eq(&v, vm)) {
                        let phase = if phase.is_empty() { "unknown" } else { phase };
                        log!("{slug}: its sandbox isn't Ready (phase {phase}); stopping it");
                        stop_vm(slug, vm);
                    }
                });
            }
        });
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

/// The running VMs (with their sandbox's phase) whose sandbox exists but
/// isn't Ready.
fn to_stop(
    running: &HashMap<String, Arc<RunningVm>>,
    sandboxes: &[openshell::Sandbox],
) -> Vec<(String, Arc<RunningVm>, String)> {
    let not_ready: HashMap<&str, &str> = sandboxes
        .iter()
        .filter(|s| !s.is_ready())
        .map(|s| (s.id.as_str(), s.phase.as_str()))
        .collect();
    let mut vms: Vec<_> = running
        .iter()
        .filter_map(|(slug, vm)| {
            let phase = not_ready.get(vm.owner_id.as_deref()?)?;
            Some((slug.clone(), vm.clone(), phase.to_string()))
        })
        .collect();
    vms.sort_by(|a, b| a.0.cmp(&b.0));
    vms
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::test_dirs;
    use crate::sandbox::registry::test_registration;

    fn manager(dirs: Dirs) -> Arc<Manager> {
        let sandboxes = SandboxTable::load(&dirs).unwrap();
        Manager::new(dirs, Arc::new(sandboxes))
    }

    fn sandbox(name: &str, id: &str) -> Scope {
        Scope::Sandbox(Sandbox {
            name: name.into(),
            id: id.into(),
        })
    }

    fn rec(slug: &str, owner_id: Option<&str>) -> VmRecord {
        VmRecord {
            slug: slug.into(),
            image_name: "img".into(),
            image: vmimage::ImageFile {
                sha256: "0".repeat(64),
                os: "rhel".into(),
                file: "f.qcow2".into(),
                format: "qcow2".into(),
                version: "10.2".into(),
                arch: "aarch64".into(),
                imported: now(),
                in_place: None,
            },
            backend: Backend::Krunkit,
            mac: None,
            created: now(),
            provisioned: false,
            owner: owner_id.map(|id| Owner {
                sandbox_id: id.into(),
                sandbox_name: "mcp-a".into(),
            }),
            memory_mib: DEFAULT_MEMORY_MIB,
            cpus: DEFAULT_CPUS,
            nested: false,
            attached: vec![],
        }
    }

    #[test]
    fn scopes() {
        let host = Scope::Host;
        let sbx = sandbox("mcp-a", "id-1");
        assert_eq!(host.key("vm").unwrap(), "vm");
        assert_eq!(host.key("vm.mcp-a").unwrap(), "vm.mcp-a");
        assert_eq!(sbx.key("vm").unwrap(), "vm.mcp-a");
        // A sandbox can't reach outside its own names.
        assert!(sbx.key("vm.mcp-b").is_err());
        assert!(sbx.key("../x").is_err());

        let mine = rec("vm.mcp-a", Some("id-1"));
        let stale = rec("vm.mcp-a", Some("id-0"));
        let hosts = rec("vm", None);
        assert!(sbx.owns(&mine));
        assert!(!sbx.owns(&stale));
        assert!(!sbx.owns(&hosts));
        assert!(host.owns(&mine) && host.owns(&hosts));
        assert_eq!(sbx.name(&mine), "vm");
        assert_eq!(host.name(&mine), "vm.mcp-a");
    }

    #[test]
    fn resolve_and_list() {
        let (_tmp, dirs) = test_dirs();
        for r in [
            rec("vm.mcp-a", Some("id-1")),
            rec("old.mcp-a", Some("id-0")),
            rec("host-vm", None),
        ] {
            fs::create_dir_all(dirs.vm(&r.slug)).unwrap();
            write_record(&dirs, &r).unwrap();
        }
        let mgr = manager(dirs);
        let sbx = sandbox("mcp-a", "id-1");
        assert_eq!(mgr.resolve(&sbx, "vm").unwrap().slug, "vm.mcp-a");
        assert!(mgr.resolve(&sbx, "old").is_err());
        assert!(mgr.resolve(&sbx, "host-vm").is_err());
        let names: Vec<String> = mgr
            .list(&sbx)
            .unwrap()
            .into_iter()
            .map(|v| v.slug)
            .collect();
        assert_eq!(names, ["vm"]);
        assert_eq!(mgr.list(&Scope::Host).unwrap().len(), 3);
        // The host can't connect to a sandbox's VM.
        let err = mgr
            .connect(&Scope::Host, "vm.mcp-a", 22, &|_| {})
            .unwrap_err();
        assert!(err.to_string().contains("belongs to a sandbox"), "{err}");
        // Deleting from a sandbox only reaches its own VMs.
        assert!(mgr.delete(&sbx, "old", &|_| {}).is_err());
        assert!(mgr.dirs.vm("old.mcp-a").exists());
    }

    #[test]
    fn publishes_only_for_registered_owners() {
        let (_tmp, dirs) = test_dirs();
        let mgr = manager(dirs.clone());
        let r = rec("vm.mcp-a", Some("id-1"));
        assert!(mgr.save_record(&r).is_err());
        assert!(!r.dir(&dirs).exists());

        let reg = test_registration("mcp-a", "id-1");
        mgr.sandboxes.register(reg).unwrap();
        mgr.save_record(&r).unwrap();
    }

    #[test]
    fn reconciles() {
        let (_tmp, dirs) = test_dirs();
        for r in [
            rec("vm.mcp-a", Some("id-1")),
            rec("old.mcp-a", Some("id-0")),
            rec("host-vm", None),
        ] {
            fs::create_dir_all(dirs.vm(&r.slug)).unwrap();
            write_record(&dirs, &r).unwrap();
        }
        let mgr = manager(dirs.clone());
        let registration = |id| test_registration("mcp-a", id);
        mgr.sandboxes.register(registration("id-0")).unwrap();
        mgr.sandboxes.register(registration("id-1")).unwrap();
        let err = mgr
            .create(
                &sandbox("mcp-a", "id-1"),
                "img",
                "old",
                "",
                &VmOptions::default(),
                &|_| {},
            )
            .unwrap_err();
        assert!(err.to_string().contains("awaiting cleanup"));
        assert!(dirs.vm("old.mcp-a").exists());
        let existing = openshell::Sandbox {
            id: "id-1".into(),
            name: "mcp-a".into(),
            phase: "Stopped".into(),
            ..Default::default()
        };
        let observed = mgr
            .sandboxes
            .reconcile(
                || {
                    mgr.sandboxes.register(test_registration("mcp-b", "id-2"))?;
                    Ok(vec![
                        existing.clone(),
                        openshell::Sandbox {
                            id: "id-2".into(),
                            name: "mcp-b".into(),
                            phase: "Pending".into(),
                            ..Default::default()
                        },
                    ])
                },
                |s| mgr.sandbox_removed(s),
            )
            .unwrap();
        // The VM phase scan covers only owners registered before the list.
        assert_eq!(observed, [existing]);
        assert!(dirs.vm("vm.mcp-a").exists());
        assert!(!dirs.vm("old.mcp-a").exists());
        assert!(dirs.vm("host-vm").exists());
        for (id, present) in [("id-0", false), ("id-1", true), ("id-2", true)] {
            assert_eq!(mgr.sandboxes.authenticate(id).is_some(), present);
        }
    }

    #[test]
    fn retries_an_incomplete_sweep_after_restart() {
        let (_tmp, dirs) = test_dirs();
        let folder = dirs.vm("vm.mcp-a");
        fs::create_dir_all(&folder).unwrap();
        let record = folder.join(crate::vm::RECORD);
        fs::write(&record, "broken").unwrap();
        let mgr = manager(dirs.clone());
        mgr.sandboxes
            .register(test_registration("mcp-a", "gone"))
            .unwrap();
        mgr.sandboxes
            .reconcile(|| Ok(vec![]), |sb| mgr.sandbox_removed(sb))
            .unwrap();
        assert!(record.exists());
        assert!(!mgr.sandboxes.is_active("gone"));
        drop(mgr);

        let mgr = manager(dirs.clone());
        assert!(mgr.sandboxes.is_active("gone")); // the registration is still on disk
        mgr.startup().unwrap();
        assert!(record.exists());
        write_record(&dirs, &rec("vm.mcp-a", Some("gone"))).unwrap();
        mgr.sandboxes
            .reconcile(|| Ok(vec![]), |sb| mgr.sandbox_removed(sb))
            .unwrap();
        assert!(!folder.exists());
        assert!(!manager(dirs).sandboxes.is_active("gone"));
    }

    #[test]
    fn reclaims_a_vm_key_before_the_old_owners_sweep() {
        let (_tmp, dirs) = test_dirs();
        let mgr = manager(dirs.clone());
        mgr.sandboxes
            .register(test_registration("mcp-a", "old"))
            .unwrap();
        mgr.save_record(&rec("vm.mcp-a", Some("old"))).unwrap();
        mgr.sandboxes
            .reconcile(
                || {
                    mgr.sandboxes.register(test_registration("mcp-a", "new"))?;
                    Ok(vec![])
                },
                |old| {
                    assert!(mgr.sandboxes.is_active("new"));
                    let e = mgr
                        .create(
                            &sandbox("mcp-a", "new"),
                            "missing",
                            "vm",
                            "",
                            &VmOptions::default(),
                            &|_| {},
                        )
                        .unwrap_err();
                    assert!(e.to_string().contains("No image"), "{e}");
                    assert!(!dirs.vm("vm.mcp-a").exists());
                    mgr.save_record(&rec("vm.mcp-a", Some("new")))?;
                    mgr.sandbox_removed(old)
                },
            )
            .unwrap();
        assert!(mgr.resolve(&sandbox("mcp-a", "new"), "vm").is_ok());
    }

    #[test]
    fn startup_collects_recordless_directories() {
        let (_tmp, dirs) = test_dirs();
        write_record(&dirs, &rec("keep", None)).unwrap();
        fs::create_dir(dirs.vm("partial")).unwrap();

        manager(dirs.clone()).startup().unwrap();

        assert!(dirs.vm("keep").exists());
        assert!(!dirs.vm("partial").exists());
    }

    #[test]
    fn stops_vms_of_sandboxes_not_ready() {
        let fake = |id: Option<&str>| {
            Arc::new(RunningVm {
                pid: 0,
                stopper: machine::Stopper::Krunkit { rest_port: 0 },
                owner_id: id.map(Into::into),
                memory_mib: DEFAULT_MEMORY_MIB,
                link: None,
                mac: String::new(),
                exited: Mutex::new(false),
                cond: Condvar::new(),
            })
        };
        let running = HashMap::from([
            ("a.ready".to_string(), fake(Some("id-ready"))),
            ("b.error".to_string(), fake(Some("id-error"))),
            ("c.completed".to_string(), fake(Some("id-completed"))),
            ("d.gone".to_string(), fake(Some("id-gone"))),
            ("host".to_string(), fake(None)),
        ]);
        let sandbox = |id: &str, phase: &str| openshell::Sandbox {
            id: id.into(),
            phase: phase.into(),
            ..Default::default()
        };
        let sandboxes = [
            sandbox("id-ready", "Ready"),
            sandbox("id-error", "Error"),
            sandbox("id-completed", "Completed"),
        ];
        let stopped: Vec<(String, String)> = to_stop(&running, &sandboxes)
            .into_iter()
            .map(|(slug, _, phase)| (slug, phase))
            .collect();
        // Gone sandboxes' VMs are deleted instead (which stops them).
        assert_eq!(
            stopped,
            [
                ("b.error".to_string(), "Error".to_string()),
                ("c.completed".to_string(), "Completed".to_string())
            ]
        );
    }

    #[test]
    fn limits() {
        let (_tmp, dirs) = test_dirs();
        let mut config = Config::load(&dirs).unwrap();
        assert_eq!(
            Limits::load(&config, None).unwrap(),
            Limits {
                count: 3,
                memory_mib: 8192,
                disk_gib: 60
            }
        );
        config.set("sandbox_vms.max_count", "1").unwrap();
        assert_eq!(Limits::load(&config, None).unwrap().count, 1);
        // A repository's override.
        config
            .set("repos.multibox.sandbox_vms.max_memory_mib", "16384")
            .unwrap();
        let limits = Limits::load(&config, Some("multibox")).unwrap();
        assert_eq!((limits.count, limits.memory_mib), (1, 16384));
        assert_eq!(
            Limits::load(&config, Some("other")).unwrap().memory_mib,
            8192
        );
    }

    #[test]
    fn quota_memory() {
        let (_tmp, dirs) = test_dirs();
        let mgr = manager(dirs);
        let owner = Owner {
            sandbox_id: "id-1".into(),
            sandbox_name: "mcp-a".into(),
        };
        let fake = |id: &str, memory_mib: u64| {
            Arc::new(RunningVm {
                pid: 0,
                stopper: machine::Stopper::Krunkit { rest_port: 0 },
                owner_id: Some(id.into()),
                memory_mib,
                link: None,
                mac: String::new(),
                exited: Mutex::new(false),
                cond: Condvar::new(),
            })
        };
        // The default limit (8 GiB) fits two 4 GiB VMs.
        mgr.running
            .lock()
            .unwrap()
            .insert("a".into(), fake("id-1", 4096));
        mgr.running
            .lock()
            .unwrap()
            .insert("b".into(), fake("id-2", 4096));
        assert!(mgr.check_start_quota(&owner, 4096).is_ok());
        // ... but not a 4 GiB VM and a 6 GiB one.
        assert!(mgr.check_start_quota(&owner, 6144).is_err());
        mgr.running
            .lock()
            .unwrap()
            .insert("c".into(), fake("id-1", 2048));
        assert!(mgr.check_start_quota(&owner, 2048).is_ok());
        assert!(mgr.check_start_quota(&owner, 4096).is_err());
        let limits = Limits::load(&Config::load(&mgr.dirs).unwrap(), None).unwrap();
        assert!(check_memory_limit(&limits, 8192).is_ok());
        assert!(check_memory_limit(&limits, 8193).is_err());
    }

    #[test]
    fn quota_count() {
        let (_tmp, dirs) = test_dirs();
        let mut config = Config::load(&dirs).unwrap();
        config.set("sandbox_vms.max_count", "1").unwrap();
        let mgr = manager(dirs.clone());
        let owner = Owner {
            sandbox_id: "id-1".into(),
            sandbox_name: "mcp-a".into(),
        };
        assert!(mgr.check_create_quota(&config, &owner).is_ok());
        let r = rec("vm.mcp-a", Some("id-1"));
        fs::create_dir_all(dirs.vm(&r.slug)).unwrap();
        write_record(&dirs, &r).unwrap();
        assert!(mgr.check_create_quota(&config, &owner).is_err());
        // Other sandboxes' VMs don't count.
        let other = Owner {
            sandbox_id: "id-2".into(),
            sandbox_name: "mcp-b".into(),
        };
        assert!(mgr.check_create_quota(&config, &other).is_ok());
    }
}
