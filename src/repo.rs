//! Repositories that sandboxes are created for (`mbox repo`), kept in
//! `[repos.<name>]` in multibox.toml.
//!
//! A repository's GitHub token is only kept in an OpenShell provider,
//! `github-<repo>`, of the `github-rw` type (`providers/github-rw.yaml`,
//! imported as needed). Its sandboxes get that provider.

use std::io::{BufRead, IsTerminal, Write};
use std::path::Path;
use std::process::Stdio;

use anyhow::{Context, Result, bail};

use crate::argv;
use crate::config::{Config, Repo};
use crate::exec::{command, find_exe, run};
use crate::feature;
use crate::paths::Dirs;
use crate::project::{Client, MAX_NAME_LEN, is_valid_slug};

/// The OpenShell provider profile for repositories' tokens.
const GITHUB_RW_PROFILE: &str = include_str!("../providers/github-rw.yaml");
const GITHUB_RW: &str = "github-rw";
/// The shortest task name a repository's prefix must leave room for.
const MIN_TASK_LEN: usize = 6;
const MAX_REPO_NAME_LEN: usize = 40;

/// The OpenShell provider holding a repository's token.
pub fn provider_name(repo: &str) -> String {
    format!("github-{repo}")
}

fn validate_name(name: &str) -> Result<()> {
    if !is_valid_slug(name) || name.len() > MAX_REPO_NAME_LEN {
        bail!(
            "Invalid repository name '{name}': use up to {MAX_REPO_NAME_LEN} lowercase letters, \
             digits and '-' (not at the start or end)"
        );
    }
    Ok(())
}

fn validate_prefix(prefix: &str) -> Result<()> {
    if !is_valid_slug(prefix) {
        bail!(
            "Invalid prefix '{prefix}': use lowercase letters, digits and '-' (not at the \
             start or end)"
        );
    }
    let room = MAX_NAME_LEN.saturating_sub(prefix.len() + 1);
    if room < MIN_TASK_LEN {
        bail!(
            "Prefix '{prefix}' is too long: sandbox names are <prefix>-<task>, at most \
             {MAX_NAME_LEN} characters, and that would leave {room} for the task"
        );
    }
    Ok(())
}

/// Only GitHub over HTTPS: the sandbox policy and the github-rw profile
/// assume github.com.
fn validate_url(url: &str) -> Result<()> {
    let path = url.strip_prefix("https://github.com/").unwrap_or_default();
    let mut parts = path.trim_end_matches('/').split('/');
    let (owner, repo) = (parts.next(), parts.next());
    if owner.is_none_or(str::is_empty) || repo.is_none_or(str::is_empty) || parts.next().is_some() {
        bail!("Expected a GitHub URL like https://github.com/<owner>/<repo>.git, not '{url}'");
    }
    Ok(())
}

/// `mbox repo add`
pub fn add(
    dirs: &Dirs,
    name: &str,
    url: &str,
    prefix: Option<&str>,
    features: &[String],
    credentials: bool,
) -> Result<()> {
    validate_name(name)?;
    validate_url(url)?;
    let prefix = prefix.unwrap_or(name);
    validate_prefix(prefix).with_context(|| {
        if prefix == name {
            "give a shorter one with --prefix".to_string()
        } else {
            String::new()
        }
    })?;
    feature::validate(features)?;
    let mut config = Config::load(dirs)?;
    if config.repo(name).is_some() {
        bail!("Repository '{name}' already exists");
    }
    if let Some(other) = config.repos().into_iter().find(|r| r.prefix == prefix) {
        bail!(
            "Repository '{}' already uses the prefix '{prefix}'",
            other.name
        );
    }
    config.set_repo(&Repo {
        name: name.into(),
        url: url.into(),
        prefix: prefix.into(),
        features: features.to_vec(),
    });
    config.save()?;
    eprintln!("Added repository '{name}' (sandboxes: {prefix}-<task>)");
    if credentials {
        set_credentials(name)?;
    } else if find_exe("openshell").is_ok_and(|o| provider_exists(&o, &provider_name(name))) {
        eprintln!(
            "Its sandboxes get the existing OpenShell provider '{}'",
            provider_name(name)
        );
    } else {
        eprintln!("Set its GitHub token with: mbox repo set-credentials {name}");
    }
    Ok(())
}

/// `mbox repo list`
pub fn list(dirs: &Dirs) -> Result<()> {
    let repos = Config::load(dirs)?.repos();
    if repos.is_empty() {
        eprintln!("No repositories; add one with 'mbox repo add'");
        return Ok(());
    }
    let mut rows = vec![[
        "NAME".to_string(),
        "PREFIX".into(),
        "URL".into(),
        "FEATURES".into(),
    ]];
    for r in repos {
        rows.push([r.name, r.prefix, r.url, r.features.join(" ")]);
    }
    crate::list::print_table(&rows);
    Ok(())
}

/// `mbox repo set-features`
pub fn set_features(dirs: &Dirs, name: &str, features: &[String]) -> Result<()> {
    feature::validate(features)?;
    let mut config = Config::load(dirs)?;
    let mut repo = config
        .repo(name)
        .with_context(|| format!("No repository '{name}'"))?;
    repo.features = features.to_vec();
    config.set_repo(&repo);
    config.save()?;
    eprintln!("Features of '{name}': {}", features.join(" "));
    Ok(())
}

/// `mbox repo delete`: the configuration and the repository's images.
/// Its provider (with the token) is left for existing sandboxes.
pub fn delete(dirs: &Dirs, name: &str) -> Result<()> {
    let mut config = Config::load(dirs)?;
    if !config.remove_repo(name) {
        bail!("No repository '{name}'");
    }
    config.save()?;
    eprintln!("Deleted repository '{name}'");
    if let Ok(podman) = find_exe("podman") {
        for client in Client::ALL {
            let image = format!("mbox-{name}-{client}");
            let removed = command(&argv![&podman, "image", "rm", &image])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|s| s.success());
            if removed {
                eprintln!("Removed image {image}");
            }
        }
    }
    eprintln!(
        "Its token is still in the OpenShell provider '{}', for existing sandboxes; \
         remove it with: openshell provider delete {0}",
        provider_name(name)
    );
    Ok(())
}

/// Read a token from the terminal without echoing it (or a line from
/// stdin, if it isn't a terminal).
fn read_token(prompt: &str) -> Result<String> {
    let stdin = std::io::stdin();
    let tty = stdin.is_terminal();
    if tty {
        eprint!("{prompt}");
        std::io::stderr().flush()?;
        let _ = std::process::Command::new("stty").arg("-echo").status();
    }
    let mut line = String::new();
    let result = stdin.lock().read_line(&mut line);
    if tty {
        let _ = std::process::Command::new("stty").arg("echo").status();
        eprintln!();
    }
    result.context("Can't read the token")?;
    let token = line.trim().to_string();
    if token.is_empty() {
        bail!("No token given");
    }
    Ok(token)
}

/// Whether OpenShell has a provider named `name`.
fn provider_exists(openshell: &Path, name: &str) -> bool {
    run(&argv![openshell, "provider", "list"]).is_ok_and(|out| {
        out.lines()
            .any(|l| l.split_whitespace().next() == Some(name))
    })
}

/// Import the github-rw provider profile if OpenShell doesn't have it.
fn ensure_profile(openshell: &Path) -> Result<()> {
    let profiles = run(&argv![openshell, "profile", "list"])?;
    if profiles
        .lines()
        .any(|l| l.split_whitespace().next() == Some(GITHUB_RW))
    {
        return Ok(());
    }
    eprintln!("Importing the {GITHUB_RW} provider profile into OpenShell");
    let dir = tempfile::tempdir()?;
    let file = dir.path().join(format!("{GITHUB_RW}.yaml"));
    std::fs::write(&file, GITHUB_RW_PROFILE)?;
    run(&argv![openshell, "profile", "import", "--file", &file])?;
    Ok(())
}

/// `mbox repo set-credentials`: store a GitHub token in the repository's
/// OpenShell provider, creating it if needed.
pub fn set_credentials(name: &str) -> Result<()> {
    let dirs = Dirs::from_env()?;
    let repo = Config::load(&dirs)?
        .repo(name)
        .with_context(|| format!("No repository '{name}'"))?;
    let openshell = find_exe("openshell")?;
    ensure_profile(&openshell)?;
    eprintln!(
        "Sandboxes for '{name}' get a GitHub token for {}.\n\
         Use a fine-grained personal access token (https://github.com/settings/personal-access-tokens)\n\
         for only that repository, with Contents and Pull requests read/write: the sandbox\n\
         can use it for anything on github.com that the token allows.",
        repo.url
    );
    let token = read_token("GitHub token: ")?;
    let provider = provider_name(name);
    let exists = provider_exists(&openshell, &provider);
    // The token goes through the environment, not the command line.
    let args = if exists {
        argv![
            &openshell,
            "provider",
            "update",
            &provider,
            "--credential",
            "GITHUB_TOKEN"
        ]
    } else {
        argv![
            &openshell,
            "provider",
            "create",
            "--name",
            &provider,
            "--type",
            GITHUB_RW,
            "--credential",
            "GITHUB_TOKEN"
        ]
    };
    let status = command(&args)
        .env("GITHUB_TOKEN", &token)
        .stdout(Stdio::null())
        .status()
        .context("Failed to run openshell")?;
    if !status.success() {
        bail!("Couldn't store the token in OpenShell provider '{provider}'");
    }
    eprintln!(
        "{} OpenShell provider '{provider}'",
        if exists { "Updated" } else { "Created" }
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::test_dirs;

    #[test]
    fn validation() {
        assert!(validate_name("multibox").is_ok());
        assert!(validate_name("Multibox").is_err());
        assert!(validate_prefix("mcp").is_ok());
        assert!(validate_prefix("multibox").is_ok());
        assert!(validate_prefix("a-very-long-pre").is_err());
        assert!(validate_url("https://github.com/owtaylor/multibox.git").is_ok());
        assert!(validate_url("https://github.com/owtaylor/multibox").is_ok());
        assert!(validate_url("https://gitlab.com/o/r.git").is_err());
        assert!(validate_url("https://github.com/owtaylor").is_err());
        assert!(validate_url("https://github.com/o/r/tree/main").is_err());
    }

    #[test]
    fn add_list_delete() {
        let (_tmp, dirs) = test_dirs();
        let url = "https://github.com/o/multibox.git";
        add(
            &dirs,
            "multibox",
            url,
            Some("mb"),
            &["tool:rust".into()],
            false,
        )
        .unwrap();
        assert!(add(&dirs, "multibox", url, None, &[], false).is_err());
        // Prefixes must differ.
        assert!(add(&dirs, "other", url, Some("mb"), &[], false).is_err());
        assert!(add(&dirs, "other", url, None, &["tool:nope".into()], false).is_err());
        // The name is the default prefix.
        add(&dirs, "other", url, None, &[], false).unwrap();
        let config = Config::load(&dirs).unwrap();
        assert_eq!(config.repo("other").unwrap().prefix, "other");
        assert_eq!(config.repo("multibox").unwrap().features, ["tool:rust"]);

        set_features(&dirs, "multibox", &["tool:rsync".into()]).unwrap();
        assert!(set_features(&dirs, "nope", &[]).is_err());
        assert_eq!(
            Config::load(&dirs)
                .unwrap()
                .repo("multibox")
                .unwrap()
                .features,
            ["tool:rsync"]
        );
        delete(&dirs, "other").unwrap();
        assert!(delete(&dirs, "other").is_err());
        assert_eq!(Config::load(&dirs).unwrap().repo_names(), ["multibox"]);
    }
}
