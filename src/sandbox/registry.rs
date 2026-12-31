//! Registrations are stored in `sandboxes/<name>.<id>.json`. The daemon
//! writes these files. Host configuration commands read them to find the
//! sandboxes using an agent or provider.

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result, anyhow, ensure};
use sha2::{Digest, Sha256};

use super::Sandbox;
use crate::daemon::{log, protocol::Registration};
use crate::exec::find_exe;
use crate::openshell;
use crate::paths::{Dirs, read_json, write_json};
use crate::project::is_valid_slug;

pub(super) fn new_token() -> Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| anyhow!("Can't get random bytes: {e}"))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

pub(super) fn token_hash(token: &str) -> String {
    Sha256::digest(token.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

impl Registration {
    pub(super) fn sandbox(&self) -> Sandbox {
        Sandbox {
            name: self.name.clone(),
            id: self.sandbox_id.clone(),
        }
    }

    /// Compare without stopping at the first differing byte.
    pub(super) fn matches_token(&self, digest: &str) -> bool {
        let a = self.token_sha256.as_bytes();
        let b = digest.as_bytes();
        a.len() == b.len() && a.iter().zip(b).fold(0, |acc, (x, y)| acc | (x ^ y)) == 0
    }

    fn validate(&self) -> Result<()> {
        ensure!(
            is_valid_slug(&self.name),
            "Invalid sandbox name in registration"
        );
        ensure!(
            !self.sandbox_id.is_empty()
                && self
                    .sandbox_id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-'),
            "Invalid OpenShell sandbox ID in registration"
        );
        Ok(())
    }
}

fn path(dirs: &Dirs, name: &str, id: &str) -> PathBuf {
    dirs.data
        .join("sandboxes")
        .join(format!("{name}.{id}.json"))
}

/// Read `<name>.<id>.json` files. Report and skip invalid records.
pub(crate) fn all(dirs: &Dirs) -> Result<Vec<Registration>> {
    let entries = match fs::read_dir(dirs.data.join("sandboxes")) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e).context("Can't read the sandbox registry"),
    };
    let mut regs = Vec::new();
    for entry in entries {
        let file = entry?.path();
        let Some((name, id)) = file
            .file_name()
            .and_then(|s| s.to_str())
            .and_then(|s| s.strip_suffix(".json"))
            .and_then(|s| s.split_once('.'))
        else {
            continue;
        };
        match read_json::<Registration>(&file) {
            Ok(Some(reg)) if reg.name == name && reg.sandbox_id == id && reg.validate().is_ok() => {
                regs.push(reg)
            }
            Ok(Some(_)) => eprintln!(
                "mbox: skipping invalid sandbox registration {}",
                file.display()
            ),
            Ok(None) => {}
            Err(e) => eprintln!("mbox: {e:#}"),
        }
    }
    Ok(regs)
}

pub(super) fn save(dirs: &Dirs, reg: &Registration) -> Result<()> {
    reg.validate()?;
    write_json(&path(dirs, &reg.name, &reg.sandbox_id), reg)
}

pub(crate) fn remove(dirs: &Dirs, reg: &Registration) -> Result<()> {
    match fs::remove_file(path(dirs, &reg.name, &reg.sandbox_id)) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => {
            return Err(e).with_context(|| {
                format!(
                    "Can't remove registration for '{}' ({})",
                    reg.name, reg.sandbox_id
                )
            });
        }
    }
    log!(
        "Removed registration for sandbox '{}' ({})",
        reg.name,
        reg.sandbox_id
    );
    Ok(())
}

/// Serialize the check and save across host registration requests. Each
/// OpenShell ID can register once, even if two requests arrive together.
pub(crate) fn register(dirs: &Dirs, reg: &Registration) -> Result<()> {
    static REGISTER: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = REGISTER.lock().unwrap();
    ensure!(
        !all(dirs)?.iter().any(|r| r.sandbox_id == reg.sandbox_id),
        "Sandbox ID '{}' is already registered",
        reg.sandbox_id
    );
    save(dirs, reg)
}

pub(crate) fn authenticate(dirs: &Dirs, token: &str) -> Result<Option<Sandbox>> {
    let digest = token_hash(token);
    // Check every registration so timing doesn't depend on which one matches.
    let mut found = None;
    for reg in all(dirs)? {
        if reg.matches_token(&digest) {
            found = Some(reg.sandbox());
        }
    }
    Ok(found)
}

pub(crate) fn repo_of(dirs: &Dirs, id: &str) -> Result<Option<String>> {
    Ok(all(dirs)?
        .into_iter()
        .find(|r| r.sandbox_id == id)
        .and_then(|r| r.repo))
}

/// Registered users of an agent or provider, in OpenShell's name order.
pub(crate) fn sandboxes_using(
    dirs: &Dirs,
    filter: impl Fn(&Registration) -> bool,
) -> Result<Vec<String>> {
    let users: HashMap<_, _> = all(dirs)?
        .into_iter()
        .filter(filter)
        .map(|r| (r.sandbox_id, r.name))
        .collect();
    if users.is_empty() {
        return Ok(Vec::new());
    }
    Ok(openshell::list_sandboxes(&find_exe("openshell")?)?
        .into_iter()
        .filter(|s| users.get(&s.id) == Some(&s.name))
        .map(|s| s.name)
        .collect())
}

#[cfg(test)]
pub(crate) fn test_registration(name: &str, id: &str) -> Registration {
    Registration {
        name: name.into(),
        sandbox_id: id.into(),
        token_sha256: token_hash(id),
        repo: None,
        agent: None,
        provider: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::test_dirs;

    #[test]
    fn registration_files() {
        let (_tmp, dirs) = test_dirs();
        let reg = test_registration("task", "id-1");
        save(&dirs, &reg).unwrap();
        let stored = path(&dirs, "task", "id-1");
        assert_eq!(
            read_json::<Registration>(&stored).unwrap(),
            Some(reg.clone())
        );
        for id in ["", ".", "id.a", "dir/id", "../id"] {
            assert!(save(&dirs, &test_registration("task", id)).is_err());
        }
        // Both a bound name-only record and one still waiting for an ID
        // are old formats. Neither should prevent loading the valid file.
        let folder = stored.parent().unwrap();
        write_json(&folder.join("task.json"), &reg).unwrap();
        fs::write(
            folder.join("pending.json"),
            r#"{"name":"pending","token_sha256":"unused"}"#,
        )
        .unwrap();
        fs::write(folder.join("broken.id-2.json"), "invalid json").unwrap();
        assert_eq!(all(&dirs).unwrap(), [reg]);
    }

    #[test]
    fn registrations_with_the_same_name() {
        let (_tmp, dirs) = test_dirs();
        let old = test_registration("task", "id-1");
        let mut new = test_registration("task", "id-2");
        new.repo = Some("new-repo".into());
        register(&dirs, &old).unwrap();
        register(&dirs, &new).unwrap();
        assert!(register(&dirs, &new).is_err());
        assert!(register(&dirs, &test_registration("different", "id-2")).is_err());
        assert_eq!(repo_of(&dirs, "id-1").unwrap(), None);
        assert_eq!(repo_of(&dirs, "id-2").unwrap(), new.repo);
        assert_eq!(authenticate(&dirs, "id-1").unwrap(), Some(old.sandbox()));
        remove(&dirs, &old).unwrap();
        remove(&dirs, &old).unwrap();
        assert!(authenticate(&dirs, "id-1").unwrap().is_none());
        assert_eq!(authenticate(&dirs, "id-2").unwrap(), Some(new.sandbox()));
    }
}
