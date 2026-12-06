//! Implementations of the subcommands.

use std::collections::HashSet;
use std::io::IsTerminal;

use anyhow::{Context, Result, anyhow, bail};

use crate::argv;
use crate::cli::{
    AgentCommand, ClientArgs, ConfigCommand, CreateArgs, DaemonCommand, FeatureArgs,
    ProviderCommand, RepoCommand, SelectArgs, VmCommand, VmimageCommand,
};
use crate::config::Config;
use crate::daemon::{self, client, protocol};
use crate::exec::find_exe;
use crate::feature;
use crate::image::ensure_image;
use crate::kitty::{CONNECT_VAR, Kitty, SHELL_VAR, windows_by_var};
use crate::openshell::{self, list_sandboxes};
use crate::paths::Dirs;
use crate::project::{Client, Spec, parse_target};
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
                None => open_sandbox(&kitty, &openshell, &name)?,
            }
        }
    }
    Ok(0)
}

/// Open a new OS window connected to sandbox `name`, with a shell window
/// beside it.
fn open_sandbox(kitty: &Kitty, openshell: &std::path::Path, name: &str) -> Result<()> {
    let connect_id =
        kitty.launch_os_window(CONNECT_VAR, name, &openshell::connect_argv(openshell, name))?;
    let tab = format!("window_id:{connect_id}");
    kitty.set_layouts(&tab)?;
    kitty.launch_window(
        &tab,
        SHELL_VAR,
        name,
        &openshell::shell_argv(openshell, name),
    )?;
    kitty.focus_window(&connect_id)
}

/// Open an OS window running `mbox sandbox create`; it adds the shell
/// window itself once the sandbox is ready.
fn launch_create_window(kitty: &Kitty, spec: &Spec) -> Result<()> {
    let exe = std::env::current_exe().context("Can't find the mbox executable")?;
    let client = spec.client.ok_or_else(|| anyhow!("No client chosen"))?;
    let mut cmd = argv![
        exe,
        "sandbox",
        "create",
        "--kitty-shell-window",
        format!("--{client}"),
    ];
    if spec.no_repo {
        cmd.push("--no-repo".into());
    }
    for f in &spec.features {
        cmd.extend(argv!["--feature", f]);
    }
    if spec.no_default_features {
        cmd.push("--no-default-features".into());
    }
    cmd.push(spec.target().into());
    let window_id = kitty.launch_os_window(CONNECT_VAR, &spec.name(), &cmd)?;
    kitty.set_layouts(&format!("window_id:{window_id}"))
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

/// `mbox sandbox build-image`
pub fn build_image(
    project: Option<&str>,
    client: &ClientArgs,
    features: &FeatureArgs,
) -> Result<i32> {
    let mut spec = Spec {
        project: project.unwrap_or_default().into(),
        no_repo: project.is_none(),
        client: Some(client.client().unwrap_or(Client::Bare)),
        features: features.features.clone(),
        no_default_features: features.no_default_features,
        ..Spec::default()
    };
    let dirs = Dirs::from_env()?;
    let config = Config::load(&dirs)?;
    spec.resolve(&config.repos());
    if let Some(project) = project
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
    let mut spec = Spec {
        client: args.client.client(),
        no_repo: args.no_repo,
        features: args.features.features.clone(),
        no_default_features: args.features.no_default_features,
        ..Spec::default()
    };
    if let Some(target) = &args.target {
        if args.no_repo {
            if target.contains('/') {
                bail!("With --no-repo, give just a name for the sandbox, not <repo>/<task>");
            }
            spec.slug = target.clone();
        } else {
            (spec.project, spec.slug) = parse_target(target)?;
        }
    }
    let repos = Config::load(&Dirs::from_env()?)?.repos();
    spec.resolve(&repos);

    if args.interactive {
        if args.no_repo {
            bail!("--interactive doesn't support --no-repo");
        }
        if !(std::io::stdin().is_terminal() && std::io::stdout().is_terminal()) {
            bail!("--interactive needs a terminal");
        }
        let existing = existing_names(&find_exe("openshell")?)?;
        match tui::with_terminal(|t| tui::form::run(t, spec, existing, repos))? {
            Some(s) => spec = s,
            None => return Ok(0),
        }
    } else if args.target.is_none() || spec.client.is_none() {
        bail!(
            "Specify --claude, --codex or --bare and <repo>/<task> (or --no-repo and a name; \
             or use -i)"
        );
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
