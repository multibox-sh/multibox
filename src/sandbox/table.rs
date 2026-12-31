//! The daemon's live sandbox registrations, keyed by OpenShell ID. A new
//! sandbox gets a new ID even when it reuses a name.
//!
//! # Sandbox-owned resources
//!
//! OpenShell can delete a sandbox while one of its requests is still
//! creating a resource. To clean up without scanning every resource on
//! every poll, each resource type participates in publication and sweeping.
//!
//! 1. Store the owner's ID and use [`SandboxTable::publish`] when writing
//!    an owned record or making a resource visible in memory. Acquire the
//!    resource's operation lock before calling `publish`. If publication is
//!    refused, the creator cleans up any unpublished work.
//! 2. Add the resource's sweep to the removal callback in [`super::lifecycle`].
//!    For each candidate, take its operation lock and check the owner ID
//!    before deleting it. Another sandbox may have reused the same key.
//!    The sweep must be safe to retry after a partial failure.
//!
//! Publication and retirement take the same table lock. Once a poll marks
//! an owner retired, its sweep can find everything published before that
//! point, and later publication attempts fail. The poll releases the table
//! lock before sweeping and keeps the registration on disk until cleanup
//! succeeds, so a later poll or daemon startup can retry.
//!
//! Slow work can be staged before publication. VM creation publishes its
//! record early to reserve quota and pin the image, then holds the per-VM
//! lock through disk provisioning. A sweep waiting for that lock also
//! delays other sweeps and VM phase checks on the same poll thread.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use anyhow::{Result, ensure};

use super::{Sandbox, registry};
use crate::daemon::{log, protocol::Registration};
use crate::openshell;
use crate::paths::Dirs;

struct Entry {
    reg: Registration,
    retired: bool,
}

/// The mutex covers registration writes and their matching in-memory updates,
/// as well as publication and retirement.
pub(crate) struct SandboxTable {
    dirs: Dirs,
    entries: Mutex<HashMap<String, Entry>>,
}

impl SandboxTable {
    pub(crate) fn load(dirs: &Dirs) -> Result<Self> {
        let mut entries = HashMap::new();
        for reg in registry::all(dirs)? {
            let entry = Entry {
                reg,
                retired: false,
            };
            entries.insert(entry.reg.sandbox_id.clone(), entry);
        }
        Ok(Self {
            dirs: dirs.clone(),
            entries: Mutex::new(entries),
        })
    }

    pub(crate) fn register(&self, reg: Registration) -> Result<()> {
        let mut entries = self.entries.lock().unwrap();
        ensure!(
            !entries.contains_key(&reg.sandbox_id),
            "Sandbox ID '{}' is already registered",
            reg.sandbox_id
        );
        registry::save(&self.dirs, &reg)?;
        let entry = Entry {
            reg,
            retired: false,
        };
        entries.insert(entry.reg.sandbox_id.clone(), entry);
        Ok(())
    }

    pub(crate) fn authenticate(&self, token: &str) -> Option<Sandbox> {
        let digest = registry::token_hash(token);
        // Check every registration so timing doesn't depend on which one matches.
        let mut found = None;
        for entry in self.entries.lock().unwrap().values() {
            if entry.reg.matches_token(&digest) && !entry.retired {
                found = Some(entry.reg.sandbox());
            }
        }
        found
    }

    pub(crate) fn repo_of(&self, id: &str) -> Option<String> {
        let entries = self.entries.lock().unwrap();
        entries.get(id).filter(|e| !e.retired)?.reg.repo.clone()
    }

    /// Run `save` under the table lock if `id` is registered and active.
    /// The caller already holds the resource's operation lock.
    pub(crate) fn publish<T>(&self, id: &str, save: impl FnOnce() -> Result<T>) -> Result<T> {
        let entries = self.entries.lock().unwrap();
        ensure!(
            entries.get(id).is_some_and(|entry| !entry.retired),
            "Sandbox {id} is no longer active"
        );
        save()
    }

    pub(crate) fn is_active(&self, id: &str) -> bool {
        self.entries
            .lock()
            .unwrap()
            .get(id)
            .is_some_and(|e| !e.retired)
    }

    /// Return observations for owners registered before the list call and
    /// retire the ones missing from it. Only the poll thread retires owners.
    fn retire_missing(
        &self,
        list: impl FnOnce() -> Result<Vec<openshell::Sandbox>>,
    ) -> Result<Vec<openshell::Sandbox>> {
        let mut missing: HashSet<_> = self
            .entries
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, entry)| !entry.retired)
            .map(|(id, _)| id.clone())
            .collect();
        if missing.is_empty() {
            return Ok(Vec::new());
        }
        let mut observed = Vec::new();
        for sandbox in list()? {
            if missing.remove(&sandbox.id) {
                observed.push(sandbox);
            }
        }
        let mut entries = self.entries.lock().unwrap();
        for id in missing {
            if let Some(entry) = entries.get_mut(&id) {
                entry.retired = true;
            }
        }
        Ok(observed)
    }

    /// Sweep retired owners and return the live owners observed by this poll.
    pub(crate) fn reconcile(
        &self,
        list: impl FnOnce() -> Result<Vec<openshell::Sandbox>>,
        mut sweep: impl FnMut(&Sandbox) -> Result<()>,
    ) -> Result<Vec<openshell::Sandbox>> {
        let result = self.retire_missing(list);
        // Retry already retired owners even when OpenShell is unavailable.
        let retired: Vec<_> = self
            .entries
            .lock()
            .unwrap()
            .values()
            .filter(|e| e.retired)
            .map(|e| e.reg.sandbox())
            .collect();
        for sandbox in retired {
            if let Err(e) = sweep(&sandbox).and_then(|()| self.remove(&sandbox.id)) {
                log!(
                    "Can't clean up sandbox '{}' ({}): {e:#}",
                    sandbox.name,
                    sandbox.id
                );
            }
        }
        result
    }

    fn remove(&self, id: &str) -> Result<()> {
        let mut entries = self.entries.lock().unwrap();
        if let Some(entry) = entries.get(id) {
            registry::remove(&self.dirs, &entry.reg)?;
            entries.remove(id);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::test_dirs;
    use crate::sandbox::registry::test_registration;

    #[test]
    fn retry_failed_registration_writes() {
        let (_tmp, dirs) = test_dirs();
        let table = SandboxTable::load(&dirs).unwrap();
        let reg = test_registration("task", "id-1");
        let folder = dirs.data.join("sandboxes");
        let file = folder.join("task.id-1.json");

        // A directory in the record's place makes both save and unlink fail.
        std::fs::create_dir_all(&file).unwrap();
        assert!(table.register(reg.clone()).is_err());
        assert!(table.authenticate("id-1").is_none());
        std::fs::remove_dir(&file).unwrap();
        table.register(reg.clone()).unwrap();

        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        table.reconcile(|| Ok(vec![]), |_| Ok(())).unwrap();
        assert!(table.authenticate("id-1").is_none());
        assert!(table.register(reg.clone()).is_err());
        std::fs::remove_dir(&file).unwrap();
        // All entries are retired. Cleanup can finish without OpenShell.
        table
            .reconcile(|| panic!("no active registrations"), |_| Ok(()))
            .unwrap();
        table.register(reg).unwrap();
    }

    #[test]
    fn retirement_precedes_the_sweep() {
        let (_tmp, dirs) = test_dirs();
        let table = SandboxTable::load(&dirs).unwrap();
        table.register(test_registration("task", "gone")).unwrap();
        table.register(test_registration("other", "live")).unwrap();
        let live = openshell::Sandbox {
            id: "live".into(),
            phase: "Stopped".into(),
            ..Default::default()
        };
        // A failed list is not evidence of deletion.
        assert!(
            table
                .reconcile(|| anyhow::bail!("offline"), |_| panic!("unexpected sweep"))
                .is_err()
        );
        assert!(table.is_active("gone"));
        table
            .reconcile(
                || Ok(vec![live]),
                |sandbox| {
                    assert_eq!(sandbox.id, "gone");
                    assert!(table.authenticate("gone").is_none());
                    assert!(table.publish::<()>("gone", || panic!("late save")).is_err());
                    table.publish("live", || Ok(()))?;
                    anyhow::bail!("busy disk")
                },
            )
            .unwrap();
        assert_eq!(registry::all(&dirs).unwrap().len(), 2);

        let mut retried = false;
        assert!(
            table
                .reconcile(
                    || anyhow::bail!("offline"),
                    |sandbox| {
                        assert_eq!(sandbox.id, "gone");
                        retried = true;
                        Ok(())
                    }
                )
                .is_err()
        );
        assert!(retried);
        assert_eq!(
            registry::all(&dirs).unwrap(),
            [test_registration("other", "live")]
        );
    }

    #[test]
    fn registrations_with_the_same_name() {
        let (_tmp, dirs) = test_dirs();
        let table = SandboxTable::load(&dirs).unwrap();
        let old = test_registration("task", "id-1");
        let mut new = test_registration("task", "id-2");
        new.repo = Some("new-repo".into());
        table.register(old.clone()).unwrap();
        table.register(new.clone()).unwrap();
        assert!(table.register(new.clone()).is_err());
        assert!(
            table
                .register(test_registration("different", "id-2"))
                .is_err()
        );
        assert_eq!(table.repo_of("id-1"), None);
        assert_eq!(table.repo_of("id-2"), new.repo);
        assert_eq!(table.authenticate("id-1"), Some(old.sandbox()));
        table.remove(&old.sandbox_id).unwrap();
        assert!(table.authenticate("id-1").is_none());
        assert_eq!(table.authenticate("id-2"), Some(new.sandbox()));
        let reloaded = SandboxTable::load(&dirs).unwrap();
        assert!(reloaded.authenticate("id-1").is_none());
        assert_eq!(reloaded.authenticate("id-2"), Some(new.sandbox()));
    }
}
