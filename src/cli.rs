//! Command-line definitions.

use clap::{Args, Parser, Subcommand};

use crate::project::Client;

#[derive(Debug, Parser)]
#[command(name = "mbox", about = "Manage development sandboxes", version)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Pick a sandbox and open it in the terminal
    Select(SelectArgs),
    /// Manage OpenShell sandboxes
    #[command(subcommand)]
    Sandbox(SandboxCommand),
}

#[derive(Debug, Args)]
pub struct SelectArgs {
    /// Open sandboxes in kitty windows (required)
    #[arg(long, required = true)]
    pub kitty: bool,
}

#[derive(Debug, Subcommand)]
pub enum SandboxCommand {
    /// Create a new sandbox
    Create(CreateArgs),
}

#[derive(Debug, Args)]
pub struct CreateArgs {
    /// Fill in the details in a form
    #[arg(short, long)]
    pub interactive: bool,

    #[command(flatten)]
    pub client: ClientArgs,

    /// Project and task/branch name
    #[arg(value_name = "PROJECT/TASK")]
    pub target: Option<String>,

    /// Internal: add a shell window to the current kitty tab once ready
    #[arg(long, hide = true)]
    pub kitty_shell_window: bool,
}

#[derive(Debug, Args)]
#[group(multiple = false)]
pub struct ClientArgs {
    /// Run claude in the sandbox
    #[arg(long)]
    pub claude: bool,
    /// Run codex in the sandbox
    #[arg(long)]
    pub codex: bool,
    /// Just a shell
    #[arg(long)]
    pub bare: bool,
}

impl ClientArgs {
    pub fn client(&self) -> Option<Client> {
        match (self.claude, self.codex, self.bare) {
            (true, _, _) => Some(Client::Claude),
            (_, true, _) => Some(Client::Codex),
            (_, _, true) => Some(Client::Bare),
            _ => None,
        }
    }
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
        let cli = Cli::try_parse_from(["mbox", "sandbox", "create", "--codex", "p/t"]).unwrap();
        let Command::Sandbox(SandboxCommand::Create(args)) = cli.command else {
            panic!()
        };
        assert_eq!(args.client.client(), Some(Client::Codex));
        assert_eq!(args.target.as_deref(), Some("p/t"));
        assert!(Cli::try_parse_from(["mbox", "sandbox", "create", "--codex", "--bare"]).is_err());
        assert!(Cli::try_parse_from(["mbox", "select"]).is_err());
    }
}
