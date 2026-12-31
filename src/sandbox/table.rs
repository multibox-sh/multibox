//! The live sandbox registrations shared by the daemon's request and
//! reconcile threads. OpenShell IDs are unique even across name reuse.

use std::collections::HashMap;
use std::sync::Mutex;

use anyhow::{Result, ensure};

use super::{Sandbox, registry};
use crate::daemon::protocol::Registration;
use crate::paths::Dirs;

/// Hold the table lock across each disk write and the matching memory
/// update. A failed write leaves the previous registration in effect.
pub(crate) struct SandboxTable {
    dirs: Dirs,
    entries: Mutex<HashMap<String, Registration>>,
}

impl SandboxTable {
    pub(crate) fn load(dirs: &Dirs) -> Result<Self> {
        let entries = registry::all(dirs)?
            .into_iter()
            .map(|r| (r.sandbox_id.clone(), r))
            .collect();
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
        entries.insert(reg.sandbox_id.clone(), reg);
        Ok(())
    }

    pub(crate) fn authenticate(&self, token: &str) -> Option<Sandbox> {
        let digest = registry::token_hash(token);
        // Check every registration so timing doesn't depend on which one matches.
        let mut found = None;
        for reg in self.entries.lock().unwrap().values() {
            if reg.matches_token(&digest) {
                found = Some(reg.sandbox());
            }
        }
        found
    }

    pub(crate) fn repo_of(&self, id: &str) -> Option<String> {
        self.entries.lock().unwrap().get(id)?.repo.clone()
    }

    /// Save an owned resource while its owner is active. The callback runs
    /// under the table lock; prepare the resource and acquire its lock first.
    pub(crate) fn publish<T>(&self, id: &str, save: impl FnOnce() -> Result<T>) -> Result<T> {
        let entries = self.entries.lock().unwrap();
        ensure!(entries.contains_key(id), "Sandbox {id} is no longer active");
        save()
    }

    pub(crate) fn ids(&self) -> Vec<String> {
        self.entries.lock().unwrap().keys().cloned().collect()
    }

    pub(crate) fn remove(&self, id: &str) -> Result<()> {
        let mut entries = self.entries.lock().unwrap();
        if let Some(reg) = entries.get(id) {
            registry::remove(&self.dirs, reg)?;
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
    fn failed_writes_leave_the_table_unchanged() {
        let (_tmp, dirs) = test_dirs();
        let table = SandboxTable::load(&dirs).unwrap();
        let reg = test_registration("task", "id-1");
        let folder = dirs.data.join("sandboxes");
        let file = folder.join("task.id-1.json");

        // A directory in the record's place makes both save and unlink fail.
        std::fs::create_dir_all(&file).unwrap();
        assert!(table.register(reg.clone()).is_err());
        assert!(table.ids().is_empty());
        std::fs::remove_dir(&file).unwrap();
        table.register(reg.clone()).unwrap();

        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        assert!(table.remove(&reg.sandbox_id).is_err());
        assert_eq!(table.authenticate("id-1"), Some(reg.sandbox()));
        std::fs::remove_dir(&file).unwrap();
        // The file is already gone. The retry can now forget the owner.
        table.remove(&reg.sandbox_id).unwrap();
        assert!(table.ids().is_empty());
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
