//! Talking to the `openshell` CLI.

use std::collections::HashSet;
use std::path::Path;
use std::process::Stdio;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Deserializer};

use crate::argv;
use crate::exec::{Argv, command, run};

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct Sandbox {
    /// OpenShell's stable id for the sandbox.
    #[serde(default, deserialize_with = "lenient_string")]
    pub id: String,
    #[serde(default, deserialize_with = "lenient_string")]
    pub name: String,
    #[serde(default, deserialize_with = "lenient_string")]
    pub phase: String,
    #[serde(default, deserialize_with = "lenient_string")]
    pub created_at: String,
}

impl Sandbox {
    pub fn is_ready(&self) -> bool {
        self.phase == "Ready"
    }
}

/// Accept strings, numbers, or null, rendering everything as a string.
fn lenient_string<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(match serde_json::Value::deserialize(d)? {
        serde_json::Value::Null => String::new(),
        serde_json::Value::String(s) => s,
        other => other.to_string(),
    })
}

#[derive(Debug, Default, Deserialize)]
struct ListPage {
    #[serde(default)]
    sandboxes: Option<Vec<Sandbox>>,
    #[serde(default)]
    next_page_token: Option<String>,
}

/// Parse one page of `openshell sandbox list -o json`; returns the
/// sandboxes and the token for the next page (if any).
fn parse_page(json: &str) -> Result<(Vec<Sandbox>, Option<String>)> {
    let page: ListPage =
        serde_json::from_str(json).context("Can't parse 'openshell sandbox list' output")?;
    let token = page.next_page_token.filter(|t| !t.is_empty());
    Ok((page.sandboxes.unwrap_or_default(), token))
}

pub fn list_argv(openshell: &Path, page_token: Option<&str>) -> Argv {
    let mut args = argv![openshell, "sandbox", "list", "-o", "json"];
    if let Some(token) = page_token {
        args.extend(argv!["--page-token", token]);
    }
    args
}

/// All sandboxes, sorted by name.
pub fn list_sandboxes(openshell: &Path) -> Result<Vec<Sandbox>> {
    let mut sandboxes = Vec::new();
    let mut token: Option<String> = None;
    loop {
        let (page, next) = parse_page(&run(&list_argv(openshell, token.as_deref()))?)?;
        sandboxes.extend(page);
        match next {
            Some(t) => token = Some(t),
            None => break,
        }
    }
    sandboxes.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(sandboxes)
}

pub fn connect_argv(openshell: &Path, name: &str) -> Argv {
    argv![openshell, "sandbox", "connect", name]
}

pub fn shell_argv(openshell: &Path, name: &str) -> Argv {
    argv![openshell, "sandbox", "exec", "-n", name, "--", "/bin/bash"]
}

/// The names of OpenShell's providers.
pub fn provider_names(openshell: &Path) -> Result<HashSet<String>> {
    Ok(parse_provider_names(&run(&argv![
        openshell, "provider", "list"
    ])?))
}

/// The names in `openshell provider list`'s table (the first column, after
/// the header).
fn parse_provider_names(table: &str) -> HashSet<String> {
    table
        .lines()
        .skip(1)
        .filter_map(|l| l.split_whitespace().next())
        .map(str::to_string)
        .collect()
}

/// Whether OpenShell has a provider named `name`.
pub fn provider_exists(openshell: &Path, name: &str) -> bool {
    provider_names(openshell).is_ok_and(|names| names.contains(name))
}

/// Import provider profile `id` (the YAML `profile`) if OpenShell doesn't
/// have it.
pub fn ensure_profile(openshell: &Path, id: &str, profile: &str) -> Result<()> {
    let profiles = run(&argv![openshell, "profile", "list"])?;
    if profiles
        .lines()
        .any(|l| l.split_whitespace().next() == Some(id))
    {
        return Ok(());
    }
    eprintln!("Importing the {id} provider profile into OpenShell");
    let dir = tempfile::tempdir()?;
    let file = dir.path().join(format!("{id}.yaml"));
    std::fs::write(&file, profile)?;
    run(&argv![openshell, "profile", "import", "--file", &file])?;
    Ok(())
}

/// The command that creates provider `name` of type `profile`, or (if
/// `exists`) updates its credentials. Each credential is named, and its
/// value is passed in the environment variable of that name.
fn store_credentials_argv(
    openshell: &Path,
    name: &str,
    profile: &str,
    credentials: &[&str],
    exists: bool,
) -> Argv {
    let mut args = if exists {
        argv![openshell, "provider", "update", name]
    } else {
        argv![
            openshell, "provider", "create", "--name", name, "--type", profile
        ]
    };
    for credential in credentials {
        args.extend(argv!["--credential", credential]);
    }
    args
}

/// Store credentials in OpenShell provider `name` of type `profile`,
/// creating it if needed. `credentials` are (name, value) pairs; the values
/// go through the environment, not the command line. Returns whether the
/// provider was created.
pub fn store_credentials(
    openshell: &Path,
    name: &str,
    profile: &str,
    credentials: &[(&str, &str)],
) -> Result<bool> {
    let exists = provider_exists(openshell, name);
    let names: Vec<&str> = credentials.iter().map(|(n, _)| *n).collect();
    let status = command(&store_credentials_argv(
        openshell, name, profile, &names, exists,
    ))
    .envs(credentials.iter().copied())
    .stdout(Stdio::null())
    .status()
    .context("Failed to run openshell")?;
    if !status.success() {
        bail!("Couldn't store the credentials in OpenShell provider '{name}'");
    }
    Ok(!exists)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse() {
        let (sandboxes, token) = parse_page(
            r#"{"sandboxes": [{"id": "u1", "name": "a", "phase": "Ready", "created_at": "2026-01-01",
                "extra": 1}, {"name": "b", "created_at": 12}],
                "next_page_token": "t2"}"#,
        )
        .unwrap();
        assert_eq!(token.as_deref(), Some("t2"));
        assert_eq!(sandboxes.len(), 2);
        assert!(sandboxes[0].is_ready());
        assert_eq!(sandboxes[0].id, "u1");
        assert_eq!(sandboxes[1].phase, "");
        assert_eq!(sandboxes[1].created_at, "12");
    }

    #[test]
    fn parse_empty() {
        let (sandboxes, token) =
            parse_page(r#"{"sandboxes": null, "next_page_token": ""}"#).unwrap();
        assert!(sandboxes.is_empty());
        assert_eq!(token, None);
        assert!(parse_page("{}").unwrap().0.is_empty());
        assert!(parse_page("nope").is_err());
    }

    #[test]
    fn list_args() {
        let p = Path::new("openshell");
        assert_eq!(
            list_argv(p, Some("tok")),
            argv![
                "openshell",
                "sandbox",
                "list",
                "-o",
                "json",
                "--page-token",
                "tok"
            ]
        );
    }

    #[test]
    fn credentials_args() {
        let p = Path::new("openshell");
        assert_eq!(
            crate::exec::display(&store_credentials_argv(
                p,
                "g",
                "github-rw",
                &["A", "B"],
                false
            )),
            "openshell provider create --name g --type github-rw --credential A --credential B"
        );
        assert_eq!(
            crate::exec::display(&store_credentials_argv(p, "g", "github-rw", &["A"], true)),
            "openshell provider update g --credential A"
        );
    }

    #[test]
    fn provider_list() {
        let names = parse_provider_names(
            "NAME    TYPE           CREDENTIAL_KEYS   CONFIG_KEYS\n\
             enmaas  redhat-enmaas  2                 0\n\
             github-mb  github-rw  1  0\n",
        );
        assert_eq!(names, ["enmaas".to_string(), "github-mb".into()].into());
        assert!(parse_provider_names("No providers found.\n").is_empty());
    }
}
