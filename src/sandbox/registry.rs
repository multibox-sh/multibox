//! Sandbox registrations on disk. The daemon is the sole writer and holds
//! its sandbox table mutex across updates. Host configuration commands can
//! read atomically replaced records to find an agent's or provider's users.

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result, anyhow};
use sha2::{Digest, Sha256};

use crate::daemon::protocol::Registration;
use crate::exec::find_exe;
use crate::openshell::{Sandbox, list_sandboxes};
use crate::paths::{Dirs, read_json, write_json};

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
    /// Compare without stopping at the first difference.
    pub(super) fn matches_token(&self, digest: &str) -> bool {
        let a = self.token_sha256.as_bytes();
        let b = digest.as_bytes();
        a.len() == b.len() && a.iter().zip(b).fold(0, |acc, (x, y)| acc | (x ^ y)) == 0
    }
}

fn path(dirs: &Dirs, name: &str) -> PathBuf {
    dirs.data.join("sandboxes").join(format!("{name}.json"))
}

pub(super) fn save(dirs: &Dirs, reg: &Registration) -> Result<()> {
    write_json(&path(dirs, &reg.name), reg)
}

pub(super) fn remove(dirs: &Dirs, name: &str) -> Result<()> {
    fs::remove_file(path(dirs, name))
        .with_context(|| format!("Can't remove registration for '{name}'"))
}

pub(super) fn all(dirs: &Dirs) -> Result<Vec<Registration>> {
    let entries = match fs::read_dir(dirs.data.join("sandboxes")) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(e).context("Can't read the sandbox registry"),
    };
    let mut registrations = Vec::new();
    for entry in entries {
        let path = entry?.path();
        if path.extension().is_some_and(|e| e == "json")
            && let Some(reg) = read_json::<Registration>(&path)?
        {
            anyhow::ensure!(
                path.file_stem().and_then(|s| s.to_str()) == Some(&reg.name),
                "Sandbox name does not match {}",
                path.display()
            );
            registrations.push(reg);
        }
    }
    Ok(registrations)
}

/// Registered users of an agent or provider, in OpenShell's name order.
pub(crate) fn sandboxes_using(
    dirs: &Dirs,
    filter: impl Fn(&Registration) -> bool,
) -> Result<Vec<String>> {
    let users: HashMap<_, _> = all(dirs)?
        .into_iter()
        .filter(|r| !r.sandbox_id.is_empty() && filter(r))
        .map(|r| (r.name, r.sandbox_id))
        .collect();
    if users.is_empty() {
        return Ok(Vec::new());
    }
    Ok(existing_users(
        &users,
        list_sandboxes(&find_exe("openshell")?)?,
    ))
}

fn existing_users(users: &HashMap<String, String>, existing: Vec<Sandbox>) -> Vec<String> {
    existing
        .into_iter()
        .filter(|s| users.get(&s.name) == Some(&s.id))
        .map(|s| s.name)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reused_name_does_not_keep_the_old_provider_in_use() {
        let existing = ["one", "two"].map(|name| Sandbox {
            name: name.into(),
            id: format!("new-{name}"),
            ..Default::default()
        });
        let users = [
            ("one".into(), "old-one".into()),
            ("two".into(), "new-two".into()),
        ]
        .into();
        assert_eq!(existing_users(&users, existing.into()), ["two"]);
    }
}
