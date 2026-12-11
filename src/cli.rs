//! Command-line definitions.

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};

use crate::agent::AgentType;
use crate::daemon::protocol::{VmOptions, parse_size_mib};
use crate::provider::ProviderType;

#[derive(Debug, Parser)]
#[command(name = "mbox", about = "Manage development sandboxes", version)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// List sandboxes and VMs
    List,
    /// Pick a sandbox and open it in the terminal
    Select(SelectArgs),
    /// Open an interactive session in a sandbox or VM
    Connect(ConnectArgs),
    /// Manage OpenShell sandboxes
    #[command(subcommand)]
    Sandbox(SandboxCommand),
    /// Manage virtual machines
    #[command(subcommand)]
    Vm(VmCommand),
    /// Manage VM images
    #[command(subcommand)]
    Vmimage(VmimageCommand),
    /// Manage the daemon that runs VMs
    #[command(subcommand)]
    Daemon(DaemonCommand),
    /// Get and set values in ~/.config/multibox/multibox.toml
    #[command(subcommand)]
    Config(ConfigCommand),
    /// Features for sandbox images and policy
    #[command(subcommand)]
    Feature(FeatureCommand),
    /// Manage the repositories sandboxes are created for
    #[command(subcommand)]
    Repo(RepoCommand),
    /// Manage the agents that run in sandboxes
    #[command(subcommand)]
    Agent(AgentCommand),
    /// Manage the inference providers agents use
    #[command(subcommand)]
    Provider(ProviderCommand),
}

#[derive(Debug, Subcommand)]
pub enum VmCommand {
    /// List VMs
    List,
    /// Create and start a new VM
    Create {
        /// Image to create the VM from (see 'mbox vmimage list')
        #[arg(short, long)]
        image: String,
        #[command(flatten)]
        options: VmCreateArgs,
        /// Name of the VM (also its hostname)
        slug: String,
    },
    /// Change a VM's memory or CPUs (from its next start)
    Set {
        #[command(flatten)]
        resources: VmResourceArgs,
        /// Restart the VM now if it's running
        #[arg(long)]
        restart: bool,
        slug: String,
    },
    /// Start a stopped VM
    Start { slug: String },
    /// Stop a running VM
    Stop { slug: String },
    /// Stop a VM and start it again (reboots inside the guest stop it)
    Restart { slug: String },
    /// Delete a VM and its disk
    Delete { slug: String },
    /// Connect stdin/stdout to a VM's ssh port, starting the VM if needed
    /// (for use as an ssh ProxyCommand)
    SshProxy {
        /// <name>.mbox.test, or just <name>
        hostname: String,
        #[arg(default_value_t = 22)]
        port: u16,
    },
}

/// Memory and CPUs, for 'vm create' and 'vm set'.
#[derive(Debug, Args)]
pub struct VmResourceArgs {
    /// Memory, e.g. 8G or 6144M (a plain number is MiB) [create default: 4G]
    #[arg(short, long, value_parser = parse_memory)]
    pub memory: Option<u64>,
    /// Number of virtual CPUs [create default: 2]
    #[arg(long)]
    pub cpus: Option<u32>,
}

#[derive(Debug, Args)]
pub struct VmCreateArgs {
    #[command(flatten)]
    pub resources: VmResourceArgs,
    /// Disk size, e.g. 40G (a plain number is GiB) [default: the image's size]
    #[arg(long, value_parser = parse_disk_size)]
    pub disk_size: Option<u64>,
    /// Let the VM run VMs of its own (krunkit on an M3 or later, macOS 15 or later)
    #[arg(long)]
    pub nested: bool,
    /// Experimental: attach an image as an extra disk, for multibox in the
    /// VM to import with 'vmimage import-attached' (repeatable)
    #[arg(long, value_name = "IMAGE")]
    pub attach_image: Vec<String>,
}

impl VmCreateArgs {
    pub fn options(&self) -> VmOptions {
        VmOptions {
            memory_mib: self.resources.memory,
            cpus: self.resources.cpus,
            disk_mib: self.disk_size,
            nested: self.nested,
            attach_images: self.attach_image.clone(),
        }
    }
}

fn parse_memory(s: &str) -> Result<u64, String> {
    parse_size_mib(s, 'M').map_err(|e| e.to_string())
}

fn parse_disk_size(s: &str) -> Result<u64, String> {
    parse_size_mib(s, 'G').map_err(|e| e.to_string())
}

#[derive(Debug, Subcommand)]
pub enum DaemonCommand {
    /// Start the daemon in the background (VM commands also do this when
    /// it isn't running)
    Run {
        /// Run in the foreground, logging to stderr, instead
        #[arg(long)]
        foreground: bool,
    },
    /// Stop the daemon and all VMs
    Stop,
    /// Show whether the daemon is running
    Status,
}

#[derive(Debug, Subcommand)]
pub enum VmimageCommand {
    /// Add a new image from a downloaded RHEL KVM guest image or Fedora
    /// Cloud (Generic) image
    Import {
        /// Description of the image [default: e.g. "RHEL 10.2 (aarch64)" or "Fedora 45 (aarch64)"]
        #[arg(short, long)]
        description: Option<String>,
        /// Move the file into multibox's storage instead of copying it
        #[arg(long)]
        take: bool,
        /// Name for the image, e.g. rhel-10.2 or fedora-45
        name: String,
        /// Image file, e.g. rhel-10.2-aarch64-kvm.qcow2 or
        /// Fedora-Cloud-Base-Generic-45-1.4.aarch64.qcow2
        file: PathBuf,
    },
    /// Point an existing image at a new file
    Update {
        /// Move the file into multibox's storage instead of copying it
        #[arg(long)]
        take: bool,
        name: String,
        file: PathBuf,
    },
    /// Experimental: in a VM created with --attach-image, import the
    /// attached images in place
    ImportAttached {
        /// Where the descriptions of the attached images are (readable
        /// copies of the mbox.image.* files, which only root can read in
        /// the original directory)
        #[arg(long, default_value = "/run/credentials/@system")]
        credentials: PathBuf,
    },
    /// List images
    List,
    /// Delete an image (data used by existing VMs is kept until they are deleted)
    Delete { name: String },
}

#[derive(Debug, Subcommand)]
pub enum ConfigCommand {
    /// Print a value (exits with status 1 if unset)
    Get {
        /// Dotted key, e.g. rhel.org_id
        key: String,
    },
    /// Set a value
    Set { key: String, value: String },
    /// Remove a value
    Unset { key: String },
}

#[derive(Debug, Args)]
pub struct SelectArgs {
    /// Open sandboxes in kitty windows (required)
    #[arg(long, required = true)]
    pub kitty: bool,
}

#[derive(Debug, Args)]
pub struct ConnectArgs {
    /// Attach to the sandbox's agent (or its shell, without one); the
    /// default for a sandbox
    #[arg(long, conflicts_with = "shell")]
    pub agent: bool,
    /// Run a new shell in the sandbox, or ssh to the VM
    #[arg(long)]
    pub shell: bool,
    /// Attach to the agent again after a detach, while the sandbox is Ready
    /// (for terminal windows that close when the attach ends)
    #[arg(long, conflicts_with_all = ["shell", "vm"])]
    pub reconnect: bool,
    /// <NAME> is a sandbox (when a VM has the same name)
    #[arg(long, conflicts_with = "vm")]
    pub sandbox: bool,
    /// <NAME> is a VM (when a sandbox has the same name)
    #[arg(long)]
    pub vm: bool,
    /// Internal: on an error, wait for Enter before exiting (for terminal
    /// windows that close when the command exits)
    #[arg(long, hide = true)]
    pub hold_on_error: bool,
    /// A sandbox, a VM, or a sandbox's VM (<vm>.<sandbox>, as 'mbox list'
    /// shows it)
    pub name: String,
}

#[derive(Debug, Subcommand)]
pub enum SandboxCommand {
    /// Create a new sandbox
    Create(CreateArgs),
    /// Build a sandbox image if it's out of date ('create' does this too)
    BuildImage {
        #[command(flatten)]
        agent: AgentArgs,
        #[command(flatten)]
        repo: RepoArgs,
        #[command(flatten)]
        features: FeatureArgs,
    },
}

#[derive(Debug, Args)]
pub struct CreateArgs {
    /// Fill in the details in a form
    #[arg(short, long)]
    pub interactive: bool,

    #[command(flatten)]
    pub agent: AgentArgs,

    #[command(flatten)]
    pub repo: RepoArgs,

    #[command(flatten)]
    pub features: FeatureArgs,

    /// The task: the branch, and the sandbox's name after the repository's
    /// prefix (with --no-repo, the sandbox's whole name)
    pub task: Option<String>,

    /// Don't attach to the sandbox once it's created (without this, a
    /// terminal is needed); connect later with 'mbox connect'
    #[arg(long, short = 'd')]
    pub detach: bool,

    /// Internal: add a shell window to the current kitty tab once ready
    #[arg(long, hide = true, conflicts_with = "detach")]
    pub kitty_shell_window: bool,
}

/// The sandbox's agent: one of these is required.
#[derive(Debug, Args)]
pub struct AgentArgs {
    /// The agent to run in the sandbox (see 'mbox agent list')
    #[arg(short, long, value_name = "AGENT")]
    pub agent: Option<String>,
    /// No agent, just a shell
    #[arg(long, conflicts_with = "agent")]
    pub no_agent: bool,
}

/// The sandbox's repository: one of these is required.
#[derive(Debug, Args)]
pub struct RepoArgs {
    /// The repository to work on (see 'mbox repo list')
    #[arg(short, long, value_name = "REPO")]
    pub repo: Option<String>,
    /// No repository
    #[arg(long, conflicts_with = "repo")]
    pub no_repo: bool,
}

#[derive(Debug, Args)]
pub struct FeatureArgs {
    /// Add a feature to the sandbox's image and policy (see 'mbox feature
    /// list'; repeatable)
    #[arg(long = "feature", value_name = "FEATURE")]
    pub features: Vec<String>,
    /// Leave out the default features
    #[arg(long)]
    pub no_default_features: bool,
}

#[derive(Debug, Subcommand)]
pub enum RepoCommand {
    /// Add a repository (and set its GitHub token, unless --no-credentials)
    Add {
        /// Prefix for its sandboxes' names (<prefix>-<task>) [default: the name]
        #[arg(long)]
        prefix: Option<String>,
        /// A feature its sandboxes get (see 'mbox feature list'; repeatable)
        #[arg(long = "feature", value_name = "FEATURE")]
        features: Vec<String>,
        /// Don't ask for a GitHub token now
        #[arg(long)]
        no_credentials: bool,
        /// Name for the repository, e.g. linux-mcp-server
        name: String,
        /// Its GitHub URL, e.g. https://github.com/rhel-lightspeed/linux-mcp-server.git
        url: String,
    },
    /// List repositories
    List,
    /// Replace a repository's features
    SetFeatures {
        name: String,
        /// Features (see 'mbox feature list')
        features: Vec<String>,
    },
    /// Set the GitHub token its sandboxes get (kept in an OpenShell provider)
    SetCredentials { name: String },
    /// Delete a repository and its sandbox images
    Delete { name: String },
}

#[derive(Debug, Subcommand)]
pub enum AgentCommand {
    /// Create an agent
    Create {
        #[command(flatten)]
        agent_type: AgentTypeArgs,
        /// The inference provider it uses (see 'mbox provider list')
        #[arg(long)]
        provider: Option<String>,
        /// Name for the agent, e.g. claude
        name: String,
    },
    /// List agents
    List,
    /// Delete an agent
    Delete { name: String },
}

/// The type of an agent.
#[derive(Debug, Args)]
#[group(required = true, multiple = false)]
pub struct AgentTypeArgs {
    /// Claude Code
    #[arg(long)]
    pub claude_code: bool,
    /// Codex
    #[arg(long)]
    pub codex: bool,
}

impl AgentTypeArgs {
    pub fn agent_type(&self) -> AgentType {
        if self.claude_code {
            AgentType::ClaudeCode
        } else {
            AgentType::Codex
        }
    }
}

#[derive(Debug, Subcommand)]
pub enum ProviderCommand {
    /// Create an inference provider, storing its API key in OpenShell
    Create {
        #[command(flatten)]
        provider_type: ProviderTypeArgs,
        /// Read the key from the environment (ANTHROPIC_API_KEY,
        /// OPENAI_API_KEY or ENMAAS_KEY) instead of asking for it
        #[arg(long)]
        from_existing: bool,
        /// Name for the provider, e.g. anthropic
        name: String,
    },
    /// List inference providers
    List,
    /// Replace a provider's API key
    SetCredentials {
        /// Read the key from the environment instead of asking for it
        #[arg(long)]
        from_existing: bool,
        name: String,
    },
    /// Delete a provider, and its key
    Delete { name: String },
}

/// The type of an inference provider.
#[derive(Debug, Args)]
#[group(required = true, multiple = false)]
pub struct ProviderTypeArgs {
    /// The Anthropic API, with an API key (for Claude Code)
    #[arg(long)]
    pub anthropic_api_key: bool,
    /// The OpenAI API, with an API key (for Codex)
    #[arg(long)]
    pub openai_api_key: bool,
    /// Red Hat EnMaas (for Claude Code and Codex)
    #[arg(long)]
    pub redhat_enmaas: bool,
}

impl ProviderTypeArgs {
    pub fn provider_type(&self) -> ProviderType {
        match (self.anthropic_api_key, self.openai_api_key) {
            (true, _) => ProviderType::AnthropicApiKey,
            (_, true) => ProviderType::OpenaiApiKey,
            _ => ProviderType::RedhatEnmaas,
        }
    }
}
#[derive(Debug, Subcommand)]
pub enum FeatureCommand {
    /// List the available features
    List,
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn verify() {
        Cli::command().debug_assert();
    }

    #[test]
    fn parse_create() {
        let cli = Cli::try_parse_from(["mbox", "sandbox", "create", "-a", "codex", "-r", "p", "t"])
            .unwrap();
        let Command::Sandbox(SandboxCommand::Create(args)) = cli.command else {
            panic!()
        };
        assert_eq!(args.agent.agent.as_deref(), Some("codex"));
        assert_eq!(args.repo.repo.as_deref(), Some("p"));
        assert_eq!(args.task.as_deref(), Some("t"));
        let cli =
            Cli::try_parse_from(["mbox", "sandbox", "create", "--no-agent", "--no-repo", "t"])
                .unwrap();
        let Command::Sandbox(SandboxCommand::Create(args)) = cli.command else {
            panic!()
        };
        assert!(args.agent.no_agent && args.repo.no_repo);
        let conflicting = |a: &[&str]| {
            let argv = [&["mbox", "sandbox", "create"], a, &["t"]].concat();
            Cli::try_parse_from(argv).is_err()
        };
        assert!(conflicting(&["-a", "codex", "--no-agent"]));
        assert!(conflicting(&["-r", "p", "--no-repo"]));
        assert!(Cli::try_parse_from(["mbox", "select"]).is_err());
    }

    #[test]
    fn parse_vm_create() {
        let cli = Cli::try_parse_from([
            "mbox",
            "vm",
            "create",
            "-i",
            "img",
            "--memory",
            "8G",
            "--cpus",
            "4",
            "--disk-size",
            "40",
            "--nested",
            "dev",
        ])
        .unwrap();
        let Command::Vm(VmCommand::Create { options, .. }) = cli.command else {
            panic!()
        };
        assert_eq!(
            options.options(),
            VmOptions {
                memory_mib: Some(8192),
                cpus: Some(4),
                disk_mib: Some(40 * 1024),
                nested: true,
                attach_images: vec![],
            }
        );
        assert!(Cli::try_parse_from(["mbox", "vm", "create", "-i", "i", "-m", "8X", "v"]).is_err());
    }

    #[test]
    fn parse_provider_create() {
        let cli = Cli::try_parse_from([
            "mbox",
            "provider",
            "create",
            "--redhat-enmaas",
            "--from-existing",
            "enmaas",
        ])
        .unwrap();
        let Command::Provider(ProviderCommand::Create {
            provider_type,
            from_existing,
            name,
        }) = cli.command
        else {
            panic!()
        };
        assert_eq!(provider_type.provider_type(), ProviderType::RedhatEnmaas);
        assert!(from_existing);
        assert_eq!(name, "enmaas");
        // Exactly one type.
        assert!(Cli::try_parse_from(["mbox", "provider", "create", "p"]).is_err());
        assert!(
            Cli::try_parse_from([
                "mbox",
                "provider",
                "create",
                "--anthropic-api-key",
                "--openai-api-key",
                "p"
            ])
            .is_err()
        );
    }

    #[test]
    fn parse_agent_create() {
        let cli = Cli::try_parse_from([
            "mbox",
            "agent",
            "create",
            "--claude-code",
            "--provider",
            "anthropic",
            "claude",
        ])
        .unwrap();
        let Command::Agent(AgentCommand::Create {
            agent_type,
            provider,
            name,
        }) = cli.command
        else {
            panic!()
        };
        assert_eq!(agent_type.agent_type(), AgentType::ClaudeCode);
        assert_eq!(provider.as_deref(), Some("anthropic"));
        assert_eq!(name, "claude");
        assert!(Cli::try_parse_from(["mbox", "agent", "create", "a"]).is_err());
        assert!(
            Cli::try_parse_from(["mbox", "agent", "create", "--codex", "--claude-code", "a"])
                .is_err()
        );
    }
}
