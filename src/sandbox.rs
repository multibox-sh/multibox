//! Creating sandboxes.

use std::collections::HashSet;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};

use crate::argv;
use crate::exec::{Argv, command, echo, find_exe, hold, run};
use crate::image::{ENTRYPOINT, ensure_image};
use crate::kitty::{Kitty, SHELL_VAR};
use crate::openshell::{self, list_sandboxes};
use crate::project::Spec;

const READY_TIMEOUT: Duration = Duration::from_secs(30 * 60);
const READY_POLL: Duration = Duration::from_secs(2);

pub struct Identity {
    pub name: String,
    pub email: String,
}

pub fn existing_names(openshell: &Path) -> Result<HashSet<String>> {
    Ok(list_sandboxes(openshell)?
        .into_iter()
        .map(|s| s.name)
        .collect())
}

fn git_config(git: &Path, key: &str) -> Result<String> {
    let value = run(&argv![git, "config", "--get", key])
        .map(|v| v.trim().to_string())
        .unwrap_or_default();
    if value.is_empty() {
        bail!("git config {key} is not set");
    }
    Ok(value)
}

pub fn git_identity() -> Result<Identity> {
    let git = find_exe("git")?;
    Ok(Identity {
        name: git_config(&git, "user.name")?,
        email: git_config(&git, "user.email")?,
    })
}

pub fn create_argv(openshell: &Path, spec: &Spec, image: &str, id: &Identity) -> Result<Argv> {
    let project = spec
        .project_info()
        .ok_or_else(|| anyhow!("Unknown project '{}'", spec.project))?;
    let client = spec.client.ok_or_else(|| anyhow!("No client chosen"))?;
    let env = [
        ("GIT_AUTHOR_NAME", id.name.as_str()),
        ("GIT_AUTHOR_EMAIL", id.email.as_str()),
        ("GIT_COMMITTER_NAME", id.name.as_str()),
        ("GIT_COMMITTER_EMAIL", id.email.as_str()),
        ("SBOX_CLIENT", client.as_str()),
        ("SBOX_REPO", project.repo),
        ("SBOX_TASK", spec.slug.as_str()),
    ];
    let mut args = argv![
        openshell,
        "sandbox",
        "create",
        "--from",
        format!("localhost/{image}"),
        "--provider",
        format!("github-{}", spec.project),
        "--provider",
        "enmaas",
    ];
    for (k, v) in env {
        args.extend(argv!["--env", format!("{k}={v}")]);
    }
    args.extend(argv!["--name", spec.name(), "--", ENTRYPOINT]);
    Ok(args)
}

/// Wait for sandbox `name` to be Ready, then add a shell window to the kitty
/// tab containing `window_id`.
fn add_shell_when_ready(openshell: PathBuf, kitten: PathBuf, name: String, window_id: String) {
    let deadline = Instant::now() + READY_TIMEOUT;
    while Instant::now() < deadline {
        std::thread::sleep(READY_POLL);
        let Ok(sandboxes) = list_sandboxes(&openshell) else {
            continue;
        };
        match sandboxes
            .iter()
            .find(|s| s.name == name)
            .map(|s| s.phase.as_str())
        {
            Some("Ready") => {
                let kitty = Kitty { kitten: &kitten };
                let _ = kitty.launch_window(
                    &format!("window_id:{window_id}"),
                    SHELL_VAR,
                    &name,
                    &openshell::shell_argv(&openshell, &name),
                );
                return;
            }
            Some("Error") => return,
            _ => {}
        }
    }
}

/// Create the sandbox described by `spec`. Without `kitty_shell_window`
/// this execs `openshell sandbox create` and only returns on error; with
/// it, the create runs as a child while a shell window is added to the
/// current kitty tab once the sandbox is Ready. Returns the exit status.
pub fn create_sandbox(spec: &Spec, kitty_shell_window: bool) -> Result<i32> {
    let openshell = find_exe("openshell")?;
    if let Some(problem) = spec.problem(&existing_names(&openshell)?) {
        bail!(problem);
    }

    let kitty = if kitty_shell_window {
        let kitten = find_exe("kitten")?;
        let window_id = std::env::var("KITTY_WINDOW_ID")
            .ok()
            .filter(|v| !v.is_empty())
            .ok_or_else(|| anyhow!("--kitty-shell-window must be run inside kitty"))?;
        Some((kitten, window_id))
    } else {
        None
    };

    let image = ensure_image(&spec.project)?;
    let identity = git_identity()?;
    let args = create_argv(&openshell, spec, &image, &identity)?;
    echo(&args);

    let Some((kitten, window_id)) = kitty else {
        let err = command(&args).exec();
        return Err(err).context("Failed to run openshell");
    };

    let (o, n) = (openshell.clone(), spec.name());
    std::thread::spawn(move || add_shell_when_ready(o, kitten, n, window_id));

    let status = command(&args).status().context("Failed to run openshell")?;
    let rc = status.code().unwrap_or(1);
    if rc != 0 {
        eprintln!("mbox: openshell sandbox create exited with status {rc}");
        hold();
    }
    Ok(rc)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exec::display;
    use crate::project::Client;

    #[test]
    fn create_command() {
        let spec = Spec {
            project: "linux-mcp-server".into(),
            slug: "fix".into(),
            client: Some(Client::Codex),
        };
        let id = Identity {
            name: "A B".into(),
            email: "a@example.com".into(),
        };
        let args = create_argv(
            Path::new("openshell"),
            &spec,
            "linux-mcp-server-openshell",
            &id,
        )
        .unwrap();
        assert_eq!(
            display(&args),
            "openshell sandbox create --from localhost/linux-mcp-server-openshell \
             --provider github-linux-mcp-server --provider enmaas \
             --env 'GIT_AUTHOR_NAME=A B' --env GIT_AUTHOR_EMAIL=a@example.com \
             --env 'GIT_COMMITTER_NAME=A B' --env GIT_COMMITTER_EMAIL=a@example.com \
             --env SBOX_CLIENT=codex \
             --env SBOX_REPO=https://github.com/rhel-lightspeed/linux-mcp-server.git \
             --env SBOX_TASK=fix --name mcp-fix -- /usr/local/bin/entrypoint.sh"
        );
    }
}
