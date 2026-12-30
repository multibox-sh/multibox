//! Sandbox authentication and lifecycle tracking in the running daemon.
//!
//! The table loads the registry once at startup. It tracks the
//! OpenShell ID, observed phase and authenticated requests for each sandbox
//! until the lifecycle worker finishes cleanup and releases its name.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, bail};

use super::registry::{self, token_hash};
use crate::daemon::protocol::{Registration, RegistrationResult};
use crate::exec::find_exe;
use crate::openshell;
use crate::paths::Dirs;
use crate::vm::manager::Manager;

/// How often to look for sandboxes that are gone.
const RECONCILE_INTERVAL: Duration = Duration::from_secs(30);

/// The name and OpenShell ID identifying a sandbox as a VM owner.
#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub struct Sandbox {
    pub name: String,
    pub id: String,
}

/// Holds the registration in use for the lifetime of an authenticated request.
pub(crate) struct AuthenticatedSandbox {
    pub(crate) sandbox: Sandbox,
    _in_use: Arc<()>,
}

struct Entry {
    reg: Registration,
    phase: Option<String>,
    retry_phase: bool,
    retiring: bool,
    /// One reference here, plus one for each request using this registration.
    users: Arc<()>,
}

impl Entry {
    fn new(reg: Registration, phase: Option<String>) -> Self {
        Self {
            reg,
            phase,
            retry_phase: false,
            retiring: false,
            users: Arc::default(),
        }
    }
}

impl Registration {
    fn owner(&self) -> Sandbox {
        Sandbox {
            name: self.name.clone(),
            id: self.sandbox_id.clone(),
        }
    }
}

/// The authoritative sandbox state shared by the daemon's request and lifecycle threads.
pub struct SandboxTable {
    dirs: Dirs,
    entries: Mutex<HashMap<String, Entry>>,
}

/// Work for the single lifecycle worker, run after releasing the table mutex.
#[derive(Debug, PartialEq, Eq)]
enum Change {
    Phase { sandbox: Sandbox, phase: String },
    Removed(Sandbox),
}

impl SandboxTable {
    /// Populate the table from the sandbox registry at daemon startup.
    pub fn load(dirs: &Dirs) -> Result<Self> {
        let mut entries = HashMap::new();
        for reg in registry::all(dirs)? {
            if reg.sandbox_id.is_empty() {
                // A registration from an older daemon that never acquired an owner.
                registry::remove(dirs, &reg.name)?;
            } else {
                entries.insert(reg.name.clone(), Entry::new(reg, None));
            }
        }
        Ok(Self {
            dirs: dirs.clone(),
            entries: Mutex::new(entries),
        })
    }

    /// Set the initial phases and release stale registrations before serving
    /// requests. The VM manager will scan its own records for leftovers.
    pub(crate) fn reconcile_at_startup(&mut self) -> Result<()> {
        if self.entries.get_mut().unwrap().is_empty() {
            return Ok(());
        }
        match current_sandboxes() {
            Ok(current) => self.apply_startup_list(&current),
            Err(e) => {
                crate::daemon::log!("Can't check the state of sandboxes: {e:#}");
                Ok(())
            }
        }
    }

    fn apply_startup_list(&mut self, current: &HashMap<Sandbox, String>) -> Result<()> {
        let entries = self.entries.get_mut().unwrap();
        for (name, _) in entries.extract_if(|_, e| {
            e.phase = current.get(&e.reg.owner()).cloned();
            e.phase.is_none()
        }) {
            registry::remove(&self.dirs, &name)?;
        }
        Ok(())
    }

    /// Publish the complete registration only after its atomic write succeeds.
    /// Only the lifecycle worker can release an occupied name.
    pub(crate) fn register(&self, reg: Registration, phase: String) -> Result<RegistrationResult> {
        if !crate::project::is_valid_slug(&reg.name)
            || reg.sandbox_id.is_empty()
            || phase.is_empty()
        {
            bail!("Sandbox registration requires a valid name, ID and phase");
        }
        let mut entries = self.entries.lock().unwrap();
        if let Some(entry) = entries.get(&reg.name) {
            if entry.reg.sandbox_id != reg.sandbox_id {
                return Ok(RegistrationResult::Busy {
                    sandbox_id: entry.reg.sandbox_id.clone(),
                });
            }
            if entry.reg != reg {
                bail!(
                    "Conflicting registration for sandbox '{}' ({})",
                    reg.name,
                    reg.sandbox_id
                );
            }
        } else {
            registry::save(&self.dirs, &reg)?;
            entries.insert(reg.name.clone(), Entry::new(reg, Some(phase)));
        }
        Ok(RegistrationResult::Registered)
    }

    /// Whether this registration accepts requests, even if its sandbox is stopped.
    pub(crate) fn is_active(&self, name: &str, id: &str) -> bool {
        self.entries
            .lock()
            .unwrap()
            .get(name)
            .is_some_and(|e| e.reg.sandbox_id == id && !e.retiring)
    }

    /// Acquire a reference for the whole request, before removal can begin.
    pub(crate) fn authenticate(&self, token: &str) -> Option<AuthenticatedSandbox> {
        let digest = token_hash(token);
        let entries = self.entries.lock().unwrap();
        let mut found = None;
        for entry in entries.values() {
            if entry.reg.matches_token(&digest) && !entry.retiring {
                found = Some(AuthenticatedSandbox {
                    sandbox: entry.reg.owner(),
                    _in_use: entry.users.clone(),
                });
            }
        }
        found
    }

    pub(crate) fn repo_of(&self, name: &str, id: &str) -> Option<String> {
        self.entries
            .lock()
            .unwrap()
            .get(name)
            .filter(|e| e.reg.sandbox_id == id)?
            .reg
            .repo
            .clone()
    }

    /// Starting a VM requires an active owner whose observed phase is Ready.
    pub(crate) fn check_ready(&self, name: &str, id: &str) -> Result<()> {
        let entries = self.entries.lock().unwrap();
        let entry = entries
            .get(name)
            .filter(|e| e.reg.sandbox_id == id && !e.retiring)
            .with_context(|| format!("Sandbox '{name}' is no longer active"))?;
        let phase = entry.phase.as_deref().unwrap_or("unknown");
        if phase != "Ready" {
            bail!("Sandbox '{name}' isn't Ready (phase {phase})");
        }
        Ok(())
    }

    /// The single lifecycle worker drains each poll's queue before the
    /// next poll. Run callbacks outside the table mutex. A removal error leaves
    /// the name reserved and its owner eligible for the next poll.
    fn reconcile(
        &self,
        list: impl FnOnce() -> Result<HashMap<Sandbox, String>>,
        phase_changed: impl Fn(&Sandbox, &str) -> Result<()>,
        removed: impl Fn(&Sandbox) -> Result<()>,
    ) -> Result<()> {
        for change in self.poll(list)? {
            match change {
                Change::Phase { sandbox, phase } => {
                    if let Err(e) = phase_changed(&sandbox, &phase) {
                        crate::daemon::log!("Sandbox {} changed to {phase}: {e:#}", sandbox.name);
                        self.entries
                            .lock()
                            .unwrap()
                            .get_mut(&sandbox.name)
                            .unwrap()
                            .retry_phase = true;
                    }
                }
                Change::Removed(sandbox) => {
                    if let Err(e) = removed(&sandbox).and_then(|()| self.forget(&sandbox.name)) {
                        crate::daemon::log!(
                            "Can't clean up sandbox {} ({}): {e:#}",
                            sandbox.name,
                            sandbox.id
                        );
                    }
                }
            }
        }
        Ok(())
    }

    /// Snapshot the table before listing OpenShell. A registration arriving
    /// during the list must wait for the next poll. Only this worker removes
    /// entries, so every name in the snapshot still belongs to the same ID.
    fn poll(&self, list: impl FnOnce() -> Result<HashMap<Sandbox, String>>) -> Result<Vec<Change>> {
        let snapshot: Vec<_> = self
            .entries
            .lock()
            .unwrap()
            .values()
            .map(|e| e.reg.owner())
            .collect();
        if snapshot.is_empty() {
            return Ok(vec![]);
        }
        let current = list()?;
        let mut changes = Vec::new();
        let mut entries = self.entries.lock().unwrap();
        for sandbox in snapshot {
            let entry = entries.get_mut(&sandbox.name).unwrap();
            if let Some(phase) = current.get(&sandbox) {
                entry.retiring = false;
                if entry.phase.as_ref() != Some(phase) || entry.retry_phase {
                    entry.phase = Some(phase.clone());
                    entry.retry_phase = false;
                    changes.push(Change::Phase {
                        sandbox,
                        phase: phase.clone(),
                    });
                }
            } else {
                entry.retiring = true;
                if Arc::strong_count(&entry.users) == 1 {
                    changes.push(Change::Removed(sandbox));
                }
            }
        }
        Ok(changes)
    }

    /// Release the name after the worker finishes cleanup. A retiring entry
    /// admits no new requests.
    fn forget(&self, name: &str) -> Result<()> {
        let mut entries = self.entries.lock().unwrap();
        registry::remove(&self.dirs, name)?;
        entries.remove(name);
        Ok(())
    }
}

/// Only a complete OpenShell list can establish that a sandbox is gone.
fn current_sandboxes() -> Result<HashMap<Sandbox, String>> {
    let current = openshell::list_sandboxes(&find_exe("openshell")?)?;
    if current.iter().any(|s| s.id.is_empty() || s.name.is_empty()) {
        bail!("OpenShell listed a sandbox without a name or ID");
    }
    Ok(current
        .into_iter()
        .map(|s| {
            (
                Sandbox {
                    name: s.name,
                    id: s.id,
                },
                s.phase,
            )
        })
        .collect())
}

/// After startup, one worker polls OpenShell and runs the callbacks in order.
/// A slow callback delays the next poll, while other sandboxes stay usable.
pub(crate) fn start_reconciliation(sandboxes: Arc<SandboxTable>, mgr: Arc<Manager>) {
    std::thread::spawn(move || {
        let mut last_error = None;
        loop {
            std::thread::sleep(RECONCILE_INTERVAL);
            let result = sandboxes.reconcile(
                current_sandboxes,
                |sandbox, phase| mgr.sandbox_phase_changed(sandbox, phase),
                |sandbox| mgr.sandbox_removed(sandbox),
            );
            // Report a persistent problem once, not every time.
            let error = result.err().map(|e| format!("{e:#}"));
            if let Some(e) = &error
                && error != last_error
            {
                crate::daemon::log!("Can't check the state of sandboxes: {e}");
            }
            last_error = error;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::{test_dirs, write_json};
    use RegistrationResult::{Busy, Registered};

    fn registration(id: &str) -> Registration {
        Registration {
            name: "example".into(),
            sandbox_id: id.into(),
            token_sha256: token_hash(id),
            repo: Some("repo".into()),
            agent: None,
            provider: None,
        }
    }

    #[test]
    fn restart_keeps_registered_owners_and_prunes_stale_ones() {
        let (_tmp, dirs) = test_dirs();
        let reg = registration("id-1");
        let table = SandboxTable::load(&dirs).unwrap();
        table.register(reg.clone(), "Ready".into()).unwrap();
        write_json(
            &dirs.data.join("sandboxes/pending.json"),
            &serde_json::json!({
                "name": "pending", "token_sha256": "unused"
            }),
        )
        .unwrap();

        let mut table = SandboxTable::load(&dirs).unwrap();
        assert!(!dirs.data.join("sandboxes/pending.json").exists());
        table
            .apply_startup_list(&[(reg.owner(), "Stopped".into())].into())
            .unwrap();
        assert_eq!(table.authenticate("id-1").unwrap().sandbox, reg.owner());
        assert!(table.check_ready("example", "id-1").is_err());
        table
            .apply_startup_list(&[(registration("id-2").owner(), "Ready".into())].into())
            .unwrap();
        assert!(table.authenticate("id-1").is_none());
        assert!(registry::all(&dirs).unwrap().is_empty());
    }

    #[test]
    fn a_poll_leaves_new_registrations_for_the_next_list() {
        let (_tmp, dirs) = test_dirs();
        let table = SandboxTable::load(&dirs).unwrap();
        let reg = registration("id-1");
        let other = Registration {
            name: "other".into(),
            ..registration("id-2")
        };
        table.register(reg.clone(), "Ready".into()).unwrap();
        let changes = table
            .poll(|| {
                table.register(other.clone(), "Ready".into())?;
                Ok([(reg.owner(), "Ready".into())].into())
            })
            .unwrap();
        assert!(changes.is_empty());
        assert!(table.is_active("other", "id-2"));
    }

    #[test]
    fn failed_write_does_not_publish_the_registration() {
        let (_tmp, dirs) = test_dirs();
        std::fs::create_dir_all(&dirs.data).unwrap();
        std::fs::write(dirs.data.join("sandboxes"), "not a directory").unwrap();
        let table = SandboxTable {
            dirs,
            entries: Mutex::default(),
        };
        assert!(
            table
                .register(registration("id-1"), "Ready".into())
                .is_err()
        );
        assert!(table.authenticate("id-1").is_none());
    }

    #[test]
    fn requests_defer_cleanup_and_name_reuse_but_not_phase_changes() {
        let (_tmp, dirs) = test_dirs();
        let table = SandboxTable::load(&dirs).unwrap();
        let reg = registration("id-1");
        let next = registration("id-2");
        let ready = |reg: &Registration| table.register(reg.clone(), "Ready".into()).unwrap();
        let busy = Busy {
            sandbox_id: "id-1".into(),
        };
        assert_eq!(ready(&reg), Registered);
        let request = table.authenticate("id-1").unwrap();
        let stopped = || Ok([(reg.owner(), "Stopped".into())].into());
        table
            .reconcile(stopped, |_, _| bail!("stop failed"), |_| panic!())
            .unwrap();
        assert_eq!(
            table.poll(stopped).unwrap(),
            [Change::Phase {
                sandbox: reg.owner(),
                phase: "Stopped".into()
            }]
        );
        assert!(table.poll(stopped).unwrap().is_empty());
        assert_eq!(ready(&reg), Registered);
        assert!(table.check_ready("example", "id-1").is_err());
        let conflicting = Registration {
            token_sha256: token_hash("different"),
            ..reg.clone()
        };
        assert!(table.register(conflicting, "Ready".into()).is_err());
        assert!(table.poll(|| bail!("gateway down")).is_err());
        assert!(table.authenticate("id-1").is_some());
        let absent = || Ok(HashMap::new());
        assert!(table.poll(absent).unwrap().is_empty());
        assert!(table.authenticate("id-1").is_none());
        assert_eq!(ready(&next), busy);
        drop(request);
        table
            .reconcile(absent, |_, _| panic!(), |_| bail!("disk busy"))
            .unwrap();
        assert_eq!(ready(&next), busy);
        table
            .reconcile(
                absent,
                |_, _| panic!(),
                |owner| {
                    assert_eq!(owner, &reg.owner());
                    assert_eq!(ready(&next), busy);
                    Ok(())
                },
            )
            .unwrap();
        assert_eq!(ready(&next), Registered);
        assert!(table.authenticate("id-1").is_none());
        assert_eq!(table.authenticate("id-2").unwrap().sandbox, next.owner());
    }
}
