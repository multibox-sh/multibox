//! Sandboxes that may use the daemon, and their tokens.
//!
//! `mbox sandbox create` mints a token for the new sandbox, records it here
//! (as a hash, in `sandboxes/<name>.json` in the data directory) and passes
//! it to the sandbox in its environment. The sandbox's VMs belong to its
//! OpenShell id, not its name, but the id doesn't exist until the sandbox
//! does. So the daemon looks it up the first time the token is used, and
//! remembers it: while a sandbox with that name exists, OpenShell won't let
//! the name be reused, and a new sandbox with the name gets a new token.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::argv;
use crate::exec::{find_exe, run};
use crate::openshell::list_sandboxes;
use crate::paths::{Dirs, now, read_json, write_json};

/// Environment variable with the daemon's address, for clients in a sandbox.
pub const ADDR_ENV: &str = "MBOX_DAEMON_ADDR";
/// Environment variable with the sandbox's token.
pub const TOKEN_ENV: &str = "MBOX_DAEMON_TOKEN";
/// The host, as seen from a sandbox. (`host.containers.internal` is in the
/// sandbox's `/etc/hosts`, so network policy can't match it by name.)
pub const SANDBOX_HOST: &str = "host.openshell.internal";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Registration {
    /// The sandbox's name.
    pub name: String,
    /// sha256 of the token, in hex.
    pub token_sha256: String,
    pub created: String,
    /// The sandbox's OpenShell id, once it has been looked up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox_id: Option<String>,
    #[serde(flatten)]
    pub uses: Uses,
}

/// What a sandbox was created with, from the configuration.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Uses {
    /// The repository the sandbox is for (for its quota overrides).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    /// Its agent, and the agent's inference provider (so that they aren't
    /// deleted while the sandbox exists).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
}

/// An authenticated sandbox: its name and OpenShell id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sandbox {
    pub name: String,
    pub id: String,
}

fn dir(dirs: &Dirs) -> PathBuf {
    dirs.data.join("sandboxes")
}

fn path(dirs: &Dirs, name: &str) -> PathBuf {
    dir(dirs).join(format!("{name}.json"))
}

fn hash(token: &str) -> String {
    Sha256::digest(token.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Compare without stopping at the first difference.
fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Register sandbox `name` (replacing any earlier registration of the
/// name) and return its new token.
pub fn register(dirs: &Dirs, name: &str, uses: Uses) -> Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| anyhow!("Can't get random bytes: {e}"))?;
    let token: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    write_json(
        &path(dirs, name),
        &Registration {
            name: name.into(),
            token_sha256: hash(&token),
            created: now(),
            sandbox_id: None,
            uses,
        },
    )?;
    Ok(token)
}

/// The repository of the sandbox registered as `name`, if any.
pub fn repo_of(dirs: &Dirs, name: &str) -> Option<String> {
    read_json::<Registration>(&path(dirs, name))
        .ok()
        .flatten()
        .and_then(|r| r.uses.repo)
}

/// The names of the sandboxes that exist in OpenShell and whose
/// registrations match `filter`, sorted.
pub fn sandboxes_using(dirs: &Dirs, filter: impl Fn(&Uses) -> bool) -> Result<Vec<String>> {
    let regs: Vec<Registration> = all(dirs)?.into_iter().filter(|r| filter(&r.uses)).collect();
    if regs.is_empty() {
        return Ok(vec![]);
    }
    let existing = list_sandboxes(&find_exe("openshell")?)?;
    Ok(existing_names(
        regs,
        existing.iter().map(|s| s.name.as_str()),
    ))
}

/// The names of `regs` that are among `existing` names, sorted.
fn existing_names<'a>(
    regs: Vec<Registration>,
    existing: impl Iterator<Item = &'a str>,
) -> Vec<String> {
    let existing: HashSet<&str> = existing.collect();
    let mut names: Vec<String> = regs
        .into_iter()
        .map(|r| r.name)
        .filter(|n| existing.contains(n.as_str()))
        .collect();
    names.sort();
    names
}

/// The registration `token` belongs to, if any.
pub fn find(dirs: &Dirs, token: &str) -> Result<Option<Registration>> {
    let wanted = hash(token);
    // Check every registration, so the time doesn't depend on which matched.
    let mut found = None;
    for reg in all(dirs)? {
        if constant_time_eq(reg.token_sha256.as_bytes(), wanted.as_bytes()) {
            found = Some(reg);
        }
    }
    Ok(found)
}

/// The sandbox `token` belongs to, looking up (and remembering) its
/// OpenShell id the first time; None if the token is unknown.
pub fn authenticate(dirs: &Dirs, token: &str) -> Result<Option<Sandbox>> {
    let Some(mut reg) = find(dirs, token)? else {
        return Ok(None);
    };
    let id = match &reg.sandbox_id {
        Some(id) => id.clone(),
        None => {
            let id = lookup_id(&find_exe("openshell")?, &reg.name)?;
            reg.sandbox_id = Some(id.clone());
            write_json(&path(dirs, &reg.name), &reg)?;
            id
        }
    };
    Ok(Some(Sandbox { name: reg.name, id }))
}

/// How long a registration that was never used is kept, if no sandbox
/// has its name: `sandbox create` may have failed.
const UNUSED_LIFETIME: std::time::Duration = std::time::Duration::from_secs(24 * 3600);

/// All registrations.
pub fn all(dirs: &Dirs) -> Result<Vec<Registration>> {
    let entries = match std::fs::read_dir(dir(dirs)) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(e).context("Can't read the sandbox registry"),
    };
    let mut regs = vec![];
    for entry in entries {
        let path = entry?.path();
        if path.extension().is_some_and(|e| e == "json")
            && let Some(reg) = read_json::<Registration>(&path)?
        {
            regs.push(reg);
        }
    }
    Ok(regs)
}

/// Whether `reg` belongs to a sandbox that no longer exists, given the
/// ids and names of all existing sandboxes.
pub fn is_gone(reg: &Registration, ids: &HashSet<&str>, names: &HashSet<&str>) -> bool {
    match &reg.sandbox_id {
        Some(id) => !ids.contains(id.as_str()),
        None => {
            let old = humantime::parse_rfc3339(&reg.created)
                .ok()
                .and_then(|t| t.elapsed().ok())
                .is_none_or(|age| age > UNUSED_LIFETIME);
            old && !names.contains(reg.name.as_str())
        }
    }
}

pub fn remove(dirs: &Dirs, name: &str) -> Result<()> {
    std::fs::remove_file(path(dirs, name)).context("Can't remove a sandbox registration")
}

/// The OpenShell id of sandbox `name`.
fn lookup_id(openshell: &Path, name: &str) -> Result<String> {
    let json = run(&argv![openshell, "sandbox", "get", "-o", "json", name])
        .with_context(|| format!("Can't look up sandbox '{name}'"))?;
    parse_id(&json)
}

fn parse_id(json: &str) -> Result<String> {
    #[derive(Deserialize)]
    struct Got {
        #[serde(default)]
        id: String,
    }
    let got: Got =
        serde_json::from_str(json).context("Can't parse 'openshell sandbox get' output")?;
    if got.id.is_empty() {
        bail!("'openshell sandbox get' gave no sandbox id");
    }
    Ok(got.id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::test_dirs;

    #[test]
    fn register_and_find() {
        let (_tmp, dirs) = test_dirs();
        let t1 = register(&dirs, "mcp-a", Uses::default()).unwrap();
        let t2 = register(&dirs, "mcp-b", Uses::default()).unwrap();
        assert_eq!(t1.len(), 64);
        assert_eq!(find(&dirs, &t1).unwrap().unwrap().name, "mcp-a");
        assert_eq!(find(&dirs, &t2).unwrap().unwrap().name, "mcp-b");
        assert!(find(&dirs, "nope").unwrap().is_none());
        // Registering the name again replaces the token.
        let t3 = register(&dirs, "mcp-a", Uses::default()).unwrap();
        assert!(find(&dirs, &t1).unwrap().is_none());
        assert_eq!(find(&dirs, &t3).unwrap().unwrap().name, "mcp-a");
    }

    #[test]
    fn uses() {
        let (_tmp, dirs) = test_dirs();
        let uses = Uses {
            repo: Some("linux-mcp-server".into()),
            agent: Some("claude".into()),
            provider: Some("enmaas".into()),
        };
        register(&dirs, "mcp-a", uses.clone()).unwrap();
        register(&dirs, "inner", Uses::default()).unwrap();
        let text = std::fs::read_to_string(path(&dirs, "mcp-a")).unwrap();
        assert!(text.contains(r#""agent": "claude""#), "{text}");
        assert_eq!(repo_of(&dirs, "mcp-a").as_deref(), Some("linux-mcp-server"));
        assert_eq!(repo_of(&dirs, "inner"), None);

        // Only registrations that match, and only of existing sandboxes.
        let regs = all(&dirs).unwrap();
        assert_eq!(
            existing_names(regs.clone(), ["mcp-a", "inner", "other"].into_iter()),
            ["inner", "mcp-a"]
        );
        assert_eq!(
            existing_names(regs, ["other"].into_iter()),
            Vec::<String>::new()
        );
        // No openshell is needed when nothing matches.
        let none = sandboxes_using(&dirs, |u| u.agent.as_deref() == Some("codex")).unwrap();
        assert!(none.is_empty());
    }

    #[test]
    fn bound_id_is_kept() {
        let (_tmp, dirs) = test_dirs();
        let token = register(&dirs, "mcp-a", Uses::default()).unwrap();
        let mut reg = find(&dirs, &token).unwrap().unwrap();
        reg.sandbox_id = Some("uuid-1".into());
        write_json(&path(&dirs, "mcp-a"), &reg).unwrap();
        // No openshell lookup is needed once bound.
        assert_eq!(
            authenticate(&dirs, &token).unwrap(),
            Some(Sandbox {
                name: "mcp-a".into(),
                id: "uuid-1".into()
            })
        );
        assert_eq!(authenticate(&dirs, "nope").unwrap(), None);
    }

    #[test]
    fn gone() {
        let reg = |id: Option<&str>, created: &str| Registration {
            name: "mcp-a".into(),
            token_sha256: String::new(),
            created: created.into(),
            sandbox_id: id.map(Into::into),
            uses: Uses::default(),
        };
        let ids = HashSet::from(["id-1"]);
        let none = HashSet::new();
        let names = HashSet::from(["mcp-a"]);
        assert!(!is_gone(&reg(Some("id-1"), &now()), &ids, &none));
        assert!(is_gone(&reg(Some("id-0"), &now()), &ids, &names));
        // Unused: kept a while (sandbox create may still be running), and
        // while a sandbox has the name.
        assert!(!is_gone(&reg(None, &now()), &ids, &none));
        assert!(!is_gone(&reg(None, "2020-01-01T00:00:00Z"), &ids, &names));
        assert!(is_gone(&reg(None, "2020-01-01T00:00:00Z"), &ids, &none));
        assert_eq!(all(&test_dirs().1).unwrap(), vec![]);
    }

    #[test]
    fn ids() {
        assert_eq!(
            parse_id(r#"{"id": "948f8bcc", "name": "x", "phase": "Ready"}"#).unwrap(),
            "948f8bcc"
        );
        assert!(parse_id(r#"{"name": "x"}"#).is_err());
        assert!(parse_id("nope").is_err());
    }

    #[test]
    fn compare() {
        assert!(constant_time_eq(b"abc", b"abc"));
        assert!(!constant_time_eq(b"abc", b"abd"));
        assert!(!constant_time_eq(b"abc", b"ab"));
    }
}
