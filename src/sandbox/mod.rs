//! Sandbox creation and registration.

pub(crate) mod registry;

use std::collections::HashSet;
use std::io::IsTerminal;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};

use crate::agent::AgentType;
use crate::argv;
use crate::config::Config;
use crate::connect;
use crate::daemon::protocol::{ADDR_ENV, DAEMON_PORT, TOKEN_ENV};
use crate::exec::{Argv, command, echo, find_exe, hold, mbox_exe, run};
use crate::feature::{self, Feature};
use crate::image::{ENTRYPOINT, ensure_image};
use crate::kitty::{Kitty, SHELL_VAR};
use crate::openshell::list_sandboxes;
use crate::paths::Dirs;
use crate::project::Spec;
use crate::repo;
use crate::vm::cloudinit::fedora_mirror;

/// The host, as seen from a sandbox. (`host.containers.internal` is in the
/// sandbox's `/etc/hosts`, so network policy can't match it by name.)
const SANDBOX_HOST: &str = "host.openshell.internal";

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

/// How the sandbox reaches the mbox daemon (to manage its VMs).
pub struct DaemonAccess {
    pub port: u16,
    pub token: String,
}

pub fn create_argv(
    openshell: &Path,
    spec: &Spec,
    image: &str,
    policy: &Path,
    id: Option<&Identity>,
    daemon: &DaemonAccess,
    attach: Attach,
) -> Result<Argv> {
    let repo_url = spec.repo.as_ref().map_or("", |r| r.url.as_str());
    let agent_type = spec.agent_type().map_or("", AgentType::as_str);
    // The agent's inference provider, if it has one; the entrypoint sets the
    // agent up for the provider's type.
    let provider = spec.chosen_agent().and_then(|a| a.provider.as_ref());
    let inference = provider.map_or("", |p| p.provider_type.as_str());
    let mut env: Vec<(&str, &str)> = vec![];
    if let Some(id) = id {
        env.extend([
            ("GIT_AUTHOR_NAME", id.name.as_str()),
            ("GIT_AUTHOR_EMAIL", id.email.as_str()),
            ("GIT_COMMITTER_NAME", id.name.as_str()),
            ("GIT_COMMITTER_EMAIL", id.email.as_str()),
        ]);
    }
    let daemon_addr = format!("{}:{}", SANDBOX_HOST, daemon.port);
    env.extend([
        ("SBOX_AGENT", agent_type),
        ("SBOX_INFERENCE", inference),
        ("SBOX_REPO", repo_url),
        ("SBOX_TASK", spec.slug.as_str()),
        (ADDR_ENV, daemon_addr.as_str()),
        (TOKEN_ENV, daemon.token.as_str()),
    ]);
    let mut args = argv![
        openshell,
        "sandbox",
        "create",
        "--from",
        format!("localhost/{image}"),
        "--policy",
        policy,
    ];
    if attach == Attach::Detach {
        // The main process (a shell or an agent) is interactive, and whoever
        // connects later should find it on a terminal, not on pipes.
        args.extend(argv!["--detach", "--tty"]);
    }
    if let Some(repo) = &spec.repo {
        args.extend(argv!["--provider", repo::provider_name(&repo.name)]);
    }
    if let Some(p) = provider {
        args.extend(argv!["--provider", &p.name]);
    }
    for (k, v) in env {
        args.extend(argv!["--env", format!("{k}={v}")]);
    }
    args.extend(argv![
        // The daemon token is only good for this sandbox's VMs, so it's
        // fine for the sandbox to see it.
        "--no-credential-warnings",
        "--name",
        spec.name(),
        "--",
        ENTRYPOINT
    ]);
    Ok(args)
}

/// The policy entries for `spec`'s agent's own login: only an agent
/// without a provider logs in.
fn login_policy(spec: &Spec) -> &'static str {
    match spec.chosen_agent() {
        Some(agent) if agent.provider.is_none() => agent.agent_type.login_policy(),
        _ => "",
    }
}

/// Write the policy for sandbox `spec` (kept in `policies/<name>.yaml` in
/// the data directory, to look at) and return its path.
fn write_policy(
    dirs: &Dirs,
    spec: &Spec,
    features: &[&Feature],
    mirror: Option<&str>,
) -> Result<PathBuf> {
    let dir = dirs.data.join("policies");
    std::fs::create_dir_all(&dir).with_context(|| format!("Can't create {}", dir.display()))?;
    let path = dir.join(format!("{}.yaml", spec.name()));
    let text = feature::policy(
        features,
        login_policy(spec),
        mirror.and_then(feature::url_host),
    );
    std::fs::write(&path, text).with_context(|| format!("Can't write {}", path.display()))?;
    Ok(path)
}

/// `args` with `secret` hidden, for showing.
fn redact(args: &Argv, secret: &str) -> Argv {
    args.iter()
        .map(|a| a.to_string_lossy().replace(secret, "<token>").into())
        .collect()
}

/// Wait for sandbox `name` to be Ready, then add a shell window to the kitty
/// tab containing `window_id`.
fn add_shell_when_ready(openshell: PathBuf, kitten: PathBuf, name: String, window_id: String) {
    let Ok(mbox) = mbox_exe() else {
        return;
    };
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
                    &crate::connect::sandbox_shell_argv(&mbox, &name),
                );
                return;
            }
            Some("Error") => return,
            _ => {}
        }
    }
}

/// What `mbox sandbox create` does once the sandbox is created.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Attach {
    /// Attach this terminal to the sandbox's main process.
    Terminal,
    /// Attach, and add a shell window to the current kitty tab once the
    /// sandbox is Ready.
    KittyShellWindow,
    /// Don't attach (`--detach`).
    Detach,
}

/// Create the sandbox described by `spec`. With [`Attach::Terminal`] this
/// execs `openshell sandbox create` and only returns on error; otherwise
/// the create runs as a child. Returns the exit status.
pub fn create_sandbox(spec: &Spec, attach: Attach) -> Result<i32> {
    // Attached without a terminal, openshell would wait for good: the main
    // process gets pipes that the supervisor keeps open (so that clients
    // can come and go), so the shell or agent never sees the end of its
    // input and never exits.
    let terminal = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    if attach != Attach::Detach && !terminal {
        bail!(
            "Creating a sandbox attaches to it, which needs a terminal; use --detach to \
             create it without attaching"
        );
    }
    let openshell = find_exe("openshell")?;
    if let Some(problem) = spec.problem(&existing_names(&openshell)?) {
        bail!(problem);
    }

    let kitty = if attach == Attach::KittyShellWindow {
        let kitten = find_exe("kitten")?;
        let window_id = std::env::var("KITTY_WINDOW_ID")
            .ok()
            .filter(|v| !v.is_empty())
            .ok_or_else(|| anyhow!("--kitty-shell-window must be run inside kitty"))?;
        Some((kitten, window_id))
    } else {
        None
    };

    let dirs = Dirs::from_env()?;
    let config = Config::load(&dirs)?;
    let mirror = fedora_mirror(&config)?;
    let features = spec.features()?;
    let image = spec.image_name();
    ensure_image(&dirs, &image, &features, mirror.as_deref())?;
    let policy = write_policy(&dirs, spec, &features, mirror.as_deref())?;
    // Commits need an identity; without a repository, use it if there is
    // one (e.g. not in a test VM).
    let identity = if spec.no_repo {
        git_identity().ok()
    } else {
        Some(git_identity()?)
    };
    // The registry is on disk, so the daemon needn't be running for this.
    let agent = spec.chosen_agent();
    let uses = registry::Uses {
        repo: spec.repo.as_ref().map(|r| r.name.clone()),
        agent: agent.map(|a| a.name.clone()),
        provider: agent
            .and_then(|a| a.provider.as_ref())
            .map(|p| p.name.clone()),
    };
    let daemon = DaemonAccess {
        port: DAEMON_PORT,
        token: registry::register(&dirs, &spec.name(), uses)?,
    };
    let args = create_argv(
        &openshell,
        spec,
        &image,
        &policy,
        identity.as_ref(),
        &daemon,
        attach,
    )?;
    echo(&redact(&args, &daemon.token));

    if attach == Attach::Detach {
        let status = command(&args).status().context("Failed to run openshell")?;
        if status.success() {
            println!("Connect with: mbox connect {}", spec.name());
        }
        return Ok(status.code().unwrap_or(1));
    }
    let Some((kitten, window_id)) = kitty else {
        let err = command(&args).exec();
        return Err(err).context("Failed to run openshell");
    };

    let (o, n) = (openshell.clone(), spec.name());
    std::thread::spawn(move || add_shell_when_ready(o, kitten, n, window_id));

    let start = Instant::now();
    let status = command(&args).status().context("Failed to run openshell")?;
    let attached = connect::Attached::new(status, start.elapsed());
    if attached.code != 0 {
        eprintln!(
            "mbox: openshell sandbox create exited with status {}",
            attached.code
        );
        hold();
        return Ok(attached.code);
    }
    // A detach exits 0, and would close the window.
    connect::keep_attached(&openshell, &spec.name(), Some(attached))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exec::display;

    #[test]
    fn login_policies() {
        let mut spec = Spec {
            agent_name: "codex".into(),
            agent: Some(crate::agent::Agent {
                name: "codex".into(),
                agent_type: AgentType::Codex,
                ..crate::project::test_agent()
            }),
            ..Spec::default()
        };
        // An agent with a provider doesn't log in.
        assert_eq!(login_policy(&spec), "");
        spec.agent.as_mut().unwrap().provider = None;
        assert!(login_policy(&spec).contains("auth.openai.com"));
        spec.no_agent = true;
        assert_eq!(login_policy(&spec), "");
    }

    #[test]
    fn create_command() {
        let spec = Spec {
            project: "linux-mcp-server".into(),
            repo: Some(crate::project::test_repo()),
            slug: "fix".into(),
            agent_name: "claude".into(),
            agent: Some(crate::project::test_agent()),
            ..Spec::default()
        };
        let id = Identity {
            name: "A B".into(),
            email: "a@example.com".into(),
        };
        let daemon = DaemonAccess {
            port: 29348,
            token: "secret".into(),
        };
        let args = create_argv(
            Path::new("openshell"),
            &spec,
            "mbox-linux-mcp-server-claude-code",
            Path::new("/p/mcp-fix.yaml"),
            Some(&id),
            &daemon,
            Attach::Terminal,
        )
        .unwrap();
        assert_eq!(
            display(&args),
            "openshell sandbox create --from localhost/mbox-linux-mcp-server-claude-code \
             --policy /p/mcp-fix.yaml --provider github-linux-mcp-server --provider enmaas \
             --env 'GIT_AUTHOR_NAME=A B' --env GIT_AUTHOR_EMAIL=a@example.com \
             --env 'GIT_COMMITTER_NAME=A B' --env GIT_COMMITTER_EMAIL=a@example.com \
             --env SBOX_AGENT=claude-code --env SBOX_INFERENCE=redhat-enmaas \
             --env SBOX_REPO=https://github.com/rhel-lightspeed/linux-mcp-server.git \
             --env SBOX_TASK=fix --env MBOX_DAEMON_ADDR=host.openshell.internal:29348 \
             --env MBOX_DAEMON_TOKEN=secret --no-credential-warnings \
             --name mcp-fix -- /usr/local/bin/entrypoint.sh"
        );

        // Without a repository: no GitHub provider, and nothing to clone.
        let bare = Spec {
            no_repo: true,
            no_agent: true,
            slug: "inner".into(),
            ..Spec::default()
        };
        let text = display(
            &create_argv(
                Path::new("openshell"),
                &bare,
                "mbox-none-none",
                Path::new("/p/inner.yaml"),
                None,
                &daemon,
                Attach::Terminal,
            )
            .unwrap(),
        );
        assert!(!text.contains("github-"), "{text}");
        // No agent, so no inference; and no identity given.
        assert!(!text.contains("enmaas"), "{text}");
        assert!(
            text.contains("--env SBOX_AGENT= --env SBOX_INFERENCE= "),
            "{text}"
        );
        assert!(!text.contains("GIT_AUTHOR"), "{text}");
        assert!(text.contains("--env SBOX_REPO= "), "{text}");
        assert!(text.contains("--name inner "), "{text}");
        assert!(!display(&redact(&args, "secret")).contains("secret"));

        // Detached, on a terminal of its own.
        let detached = display(
            &create_argv(
                Path::new("openshell"),
                &bare,
                "mbox-none-none",
                Path::new("/p/inner.yaml"),
                None,
                &daemon,
                Attach::Detach,
            )
            .unwrap(),
        );
        assert!(detached.contains(" --detach --tty "), "{detached}");
        assert!(!text.contains("--detach"), "{text}");
    }
}
