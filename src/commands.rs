//! Implementations of the subcommands.

use std::collections::HashSet;
use std::io::IsTerminal;
use std::path::PathBuf;

use anyhow::{Result, bail};

use crate::argv;
use crate::cli::{
    AgentArgs, AgentCommand, ConfigCommand, ConnectArgs, CreateArgs, DaemonCommand, FeatureArgs,
    ProviderCommand, RepoArgs, RepoCommand, SelectArgs, VmCommand, VmimageCommand,
};
use crate::config::Config;
use crate::daemon::{self, client, protocol};
use crate::exec::{Argv, find_exe, mbox_exe};
use crate::feature;
use crate::image::ensure_image;
use crate::kitty::{CONNECT_VAR, Kitty, SHELL_VAR, windows_by_var};
use crate::openshell::list_sandboxes;
use crate::paths::Dirs;
use crate::project::Spec;
use crate::sandbox::{Attach, create_sandbox, existing_names};
use crate::tui::{self, select::MenuAction};
use crate::vm::cloudinit::fedora_mirror;
use crate::{vm, vmimage};

pub fn select(_args: &SelectArgs) -> Result<i32> {
    let openshell = find_exe("openshell")?;
    let kitten = find_exe("kitten")?;
    let kitty = Kitty { kitten: &kitten };

    let sandboxes = list_sandboxes(&openshell)?;
    let windows = kitty.windows()?;
    let open_names: HashSet<String> = windows_by_var(&windows, CONNECT_VAR)
        .into_keys()
        .chain(windows_by_var(&windows, SHELL_VAR).into_keys())
        .collect();

    let action = tui::with_terminal(|t| tui::select::run(t, sandboxes, open_names))?;
    match action {
        None => {}
        Some(MenuAction::Create(spec)) => launch_create_window(&kitty, &spec)?,
        Some(MenuAction::Open(name)) => {
            // Re-read kitty state: windows may have changed while the menu was up.
            let windows = kitty.windows()?;
            let existing = windows_by_var(&windows, CONNECT_VAR)
                .get(&name)
                .copied()
                .or_else(|| windows_by_var(&windows, SHELL_VAR).get(&name).copied());
            match existing {
                Some(id) => kitty.focus_window(id)?,
                None => open_sandbox(&kitty, &name)?,
            }
        }
    }
    Ok(0)
}

pub fn connect(args: &ConnectArgs) -> Result<i32> {
    use crate::connect::{Kind, Session};
    let kind = match (args.sandbox, args.vm) {
        (true, _) => Some(Kind::Sandbox),
        (_, true) => Some(Kind::Vm),
        _ => None,
    };
    let session = match (args.agent, args.shell) {
        (true, _) => Some(Session::Agent),
        (_, true) => Some(Session::Shell),
        _ => None,
    };
    crate::connect::connect(
        &Dirs::from_env()?,
        &args.name,
        kind,
        session,
        args.reconnect,
    )
}

/// Open a new OS window connected to sandbox `name`, with a shell window
/// beside it.
fn open_sandbox(kitty: &Kitty, name: &str) -> Result<()> {
    let mbox = mbox_exe()?;
    let connect_id = kitty.launch_os_window(
        CONNECT_VAR,
        name,
        &crate::connect::sandbox_agent_argv(&mbox, name),
    )?;
    let tab = format!("window_id:{connect_id}");
    kitty.set_layouts(&tab)?;
    kitty.launch_window(
        &tab,
        SHELL_VAR,
        name,
        &crate::connect::sandbox_shell_argv(&mbox, name),
    )?;
    kitty.focus_window(&connect_id)
}

/// Open an OS window running `mbox sandbox create`; it adds the shell
/// window itself once the sandbox is ready.
fn launch_create_window(kitty: &Kitty, spec: &Spec) -> Result<()> {
    let exe = mbox_exe()?;
    let window_id = kitty.launch_os_window(CONNECT_VAR, &spec.name(), &create_argv(exe, spec))?;
    kitty.set_layouts(&format!("window_id:{window_id}"))
}

/// `mbox sandbox create` for `spec`, adding a shell window when ready.
fn create_argv(exe: PathBuf, spec: &Spec) -> Argv {
    let mut cmd = argv![exe, "sandbox", "create", "--kitty-shell-window"];
    if spec.no_agent {
        cmd.push("--no-agent".into());
    } else {
        cmd.extend(argv!["-a", &spec.agent_name]);
    }
    if spec.no_repo {
        cmd.push("--no-repo".into());
    } else {
        cmd.extend(argv!["-r", &spec.project]);
    }
    for f in &spec.features {
        cmd.extend(argv!["--feature", f]);
    }
    if spec.no_default_features {
        cmd.push("--no-default-features".into());
    }
    cmd.extend(argv!["--", &spec.slug]);
    cmd
}

pub fn repo(cmd: &RepoCommand) -> Result<i32> {
    let dirs = Dirs::from_env()?;
    match cmd {
        RepoCommand::Add {
            prefix,
            features,
            no_credentials,
            name,
            url,
        } => crate::repo::add(
            &dirs,
            name,
            url,
            prefix.as_deref(),
            features,
            !no_credentials,
        )?,
        RepoCommand::List => crate::repo::list(&dirs)?,
        RepoCommand::SetFeatures { name, features } => {
            crate::repo::set_features(&dirs, name, features)?
        }
        RepoCommand::SetCredentials { name } => crate::repo::set_credentials(name)?,
        RepoCommand::Delete { name } => crate::repo::delete(&dirs, name)?,
    }
    Ok(0)
}

pub fn agent(cmd: &AgentCommand) -> Result<i32> {
    let dirs = Dirs::from_env()?;
    match cmd {
        AgentCommand::Create {
            agent_type,
            provider,
            name,
        } => crate::agent::create(&dirs, name, agent_type.agent_type(), provider.as_deref())?,
        AgentCommand::List => crate::agent::list(&dirs)?,
        AgentCommand::Delete { name } => crate::agent::delete(&dirs, name)?,
    }
    Ok(0)
}

pub fn provider(cmd: &ProviderCommand) -> Result<i32> {
    let dirs = Dirs::from_env()?;
    match cmd {
        ProviderCommand::Create {
            provider_type,
            from_existing,
            name,
        } => crate::provider::create(&dirs, name, provider_type.provider_type(), *from_existing)?,
        ProviderCommand::List => crate::provider::list(&dirs)?,
        ProviderCommand::SetCredentials {
            from_existing,
            name,
        } => crate::provider::set_credentials(&dirs, name, *from_existing)?,
        ProviderCommand::Delete { name } => crate::provider::delete(&dirs, name)?,
    }
    Ok(0)
}

/// The spec given by the options of `sandbox create` or `build-image`
/// (`-a` or `--no-agent` and `-r` or `--no-repo` are required unless
/// `interactive`).
fn spec_from_args(
    config: &Config,
    agent: &AgentArgs,
    repo: &RepoArgs,
    features: &FeatureArgs,
    interactive: bool,
) -> Result<Spec> {
    if !interactive {
        let mut missing = vec![];
        if agent.agent.is_none() && !agent.no_agent {
            missing.push("-a <agent> or --no-agent");
        }
        if repo.repo.is_none() && !repo.no_repo {
            missing.push("-r <repo> or --no-repo");
        }
        if !missing.is_empty() {
            bail!("Give {}", missing.join(", and "));
        }
    }
    // Say what's wrong with an agent that can't be used.
    if let Some(name) = &agent.agent {
        crate::agent::resolve(config, name)?;
    }
    let mut spec = Spec {
        project: repo.repo.clone().unwrap_or_default(),
        no_repo: repo.no_repo,
        agent_name: agent.agent.clone().unwrap_or_default(),
        no_agent: agent.no_agent,
        features: features.features.clone(),
        no_default_features: features.no_default_features,
        ..Spec::default()
    };
    spec.resolve(&config.repos(), &crate::agent::usable(config));
    Ok(spec)
}

/// `mbox sandbox build-image`
pub fn build_image(agent: &AgentArgs, repo: &RepoArgs, features: &FeatureArgs) -> Result<i32> {
    let dirs = Dirs::from_env()?;
    let config = Config::load(&dirs)?;
    let spec = spec_from_args(&config, agent, repo, features, false)?;
    if let Some(project) = &repo.repo
        && spec.repo.is_none()
    {
        bail!("Unknown repository '{project}' (see 'mbox repo list')");
    }
    feature::validate(&spec.features)?;
    let mirror = fedora_mirror(&config)?;
    let image = spec.image_name();
    ensure_image(&dirs, &image, &spec.features()?, mirror.as_deref())?;
    println!("{image}");
    Ok(0)
}

pub fn sandbox_create(args: &CreateArgs) -> Result<i32> {
    let config = Config::load(&Dirs::from_env()?)?;
    let mut spec = spec_from_args(
        &config,
        &args.agent,
        &args.repo,
        &args.features,
        args.interactive,
    )?;
    spec.slug = args.task.clone().unwrap_or_default();

    if args.interactive {
        if args.repo.no_repo {
            bail!("--interactive doesn't support --no-repo");
        }
        if !(std::io::stdin().is_terminal() && std::io::stdout().is_terminal()) {
            bail!("--interactive needs a terminal");
        }
        let existing = existing_names(&find_exe("openshell")?)?;
        let (repos, agents) = (config.repos(), crate::agent::usable(&config));
        match tui::with_terminal(|t| tui::form::run(t, spec, existing, repos, agents))? {
            Some(s) => spec = s,
            None => return Ok(0),
        }
    } else if args.task.is_none() {
        bail!("Give the task (or use -i)");
    }

    let attach = if args.detach {
        Attach::Detach
    } else if args.kitty_shell_window {
        Attach::KittyShellWindow
    } else {
        Attach::Terminal
    };
    create_sandbox(&spec, attach)
}

pub fn vm(cmd: &VmCommand) -> Result<i32> {
    let dirs = Dirs::from_env()?;
    match cmd {
        VmCommand::List => crate::list::list_vms()?,
        VmCommand::Create {
            image,
            options,
            slug,
        } => vm::create(&dirs, image, slug, options.options())?,
        VmCommand::Set {
            resources,
            restart,
            slug,
        } => vm::set(&dirs, slug, resources.memory, resources.cpus, *restart)?,
        VmCommand::Start { slug } => vm::start(&dirs, slug)?,
        VmCommand::Stop { slug } => vm::stop(&dirs, slug)?,
        VmCommand::Restart { slug } => vm::restart(&dirs, slug)?,
        VmCommand::Delete { slug } => vm::delete(&dirs, slug)?,
        VmCommand::SshProxy { hostname, port } => vm::ssh_proxy(&dirs, hostname, *port)?,
    }
    Ok(0)
}

pub fn daemon(cmd: &DaemonCommand) -> Result<i32> {
    let dirs = Dirs::from_env()?;
    match cmd {
        DaemonCommand::Run { foreground: true } => daemon::run(dirs)?,
        DaemonCommand::Run { foreground: false } => {
            if client::is_running(&dirs)? {
                eprintln!("The mbox daemon is already running");
            } else {
                client::start(&dirs)?;
            }
        }
        DaemonCommand::Stop => {
            if client::try_request::<()>(&dirs, protocol::Request::Shutdown)?.is_none() {
                eprintln!("The mbox daemon is not running");
            }
        }
        DaemonCommand::Status => {
            match client::try_request::<protocol::Status>(&dirs, protocol::Request::Status)? {
                Some(status) => {
                    println!("Running (pid {}, build {})", status.pid, status.build);
                    if status.build != protocol::build_id() {
                        println!("This mbox is build {}", protocol::build_id());
                    }
                    if !status.running_vms.is_empty() {
                        println!("VMs: {}", status.running_vms.join(", "));
                    }
                    println!("Log: {}", client::log_file(&dirs).display());
                }
                None => {
                    println!("Not running");
                    return Ok(1);
                }
            }
        }
    }
    Ok(0)
}

pub fn vmimage(cmd: &VmimageCommand) -> Result<i32> {
    let dirs = Dirs::from_env()?;
    match cmd {
        VmimageCommand::Import {
            description,
            take,
            name,
            file,
        } => vmimage::import(&dirs, name, description.as_deref(), file, *take)?,
        VmimageCommand::Update { take, name, file } => vmimage::update(&dirs, name, file, *take)?,
        VmimageCommand::ImportAttached { credentials } => {
            vmimage::import_attached(&dirs, credentials)?
        }
        VmimageCommand::List => vmimage::list(&dirs)?,
        VmimageCommand::Delete { name } => vmimage::delete(&dirs, name)?,
    }
    Ok(0)
}

pub fn config(cmd: &ConfigCommand) -> Result<i32> {
    let dirs = Dirs::from_env()?;
    let mut config = Config::load(&dirs)?;
    match cmd {
        ConfigCommand::Get { key } => match config.get(key)? {
            Some(value) => println!("{value}"),
            None => return Ok(1),
        },
        ConfigCommand::Set { key, value } => {
            config.set(key, value)?;
            config.save()?;
        }
        ConfigCommand::Unset { key } => {
            if !config.unset(key)? {
                bail!("{key} is not set");
            }
            config.save()?;
        }
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exec::display;
    use crate::paths::test_dirs;
    use crate::project::{test_agent, test_repo};

    #[test]
    fn create_window_command() {
        let spec = Spec {
            project: "linux-mcp-server".into(),
            repo: Some(test_repo()),
            slug: "fix".into(),
            agent_name: "claude".into(),
            agent: Some(test_agent()),
            features: vec!["tool:rust".into()],
            ..Spec::default()
        };
        assert_eq!(
            display(&create_argv("mbox".into(), &spec)),
            "mbox sandbox create --kitty-shell-window -a claude -r linux-mcp-server \
             --feature tool:rust -- fix"
        );
        let bare = Spec {
            no_repo: true,
            no_agent: true,
            no_default_features: true,
            slug: "t".into(),
            ..Spec::default()
        };
        assert_eq!(
            display(&create_argv("mbox".into(), &bare)),
            "mbox sandbox create --kitty-shell-window --no-agent --no-repo \
             --no-default-features -- t"
        );
    }

    #[test]
    fn specs_from_args() {
        let (_tmp, dirs) = test_dirs();
        let mut config = Config::load(&dirs).unwrap();
        config.set_provider("enmaas", "redhat-enmaas");
        config.set_repo(&test_repo());
        config.set_agent(&crate::config::AgentConfig {
            name: "claude".into(),
            agent_type: "claude-code".into(),
            provider: Some("enmaas".into()),
        });
        let agent = |a: Option<&str>| AgentArgs {
            agent: a.map(str::to_string),
            no_agent: a.is_none(),
        };
        let repo = |r: Option<&str>| RepoArgs {
            repo: r.map(str::to_string),
            no_repo: r.is_none(),
        };
        let features = FeatureArgs {
            features: vec![],
            no_default_features: false,
        };
        let spec = spec_from_args(
            &config,
            &agent(Some("claude")),
            &repo(Some("linux-mcp-server")),
            &features,
            false,
        )
        .unwrap();
        assert_eq!(spec.agent, Some(test_agent()));
        assert_eq!(spec.repo, Some(test_repo()));
        assert!(spec_from_args(&config, &agent(None), &repo(None), &features, false).is_ok());

        // Each choice is required, unless the form is to fill it in.
        let neither = AgentArgs {
            agent: None,
            no_agent: false,
        };
        let err = spec_from_args(&config, &neither, &repo(None), &features, false).unwrap_err();
        assert_eq!(err.to_string(), "Give -a <agent> or --no-agent");
        assert!(spec_from_args(&config, &neither, &repo(None), &features, true).is_ok());

        // An agent that can't be used is explained.
        config.remove_provider("enmaas");
        let err = spec_from_args(
            &config,
            &agent(Some("claude")),
            &repo(None),
            &features,
            false,
        )
        .unwrap_err();
        assert!(
            format!("{err:#}").contains("No provider 'enmaas'"),
            "{err:#}"
        );
    }
}
