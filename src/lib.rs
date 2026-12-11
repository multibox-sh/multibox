//! MultiBox: utilities for maintaining developer environments.

pub mod agent;
pub mod cli;
pub mod commands;
pub mod config;
pub mod connect;
pub mod daemon;
pub mod exec;
pub mod feature;
pub mod image;
pub mod kitty;
pub mod list;
pub mod openshell;
pub mod paths;
pub mod project;
pub mod provider;
pub mod repo;
pub mod sandbox;
pub mod secret;
pub mod tui;
pub mod vm;
pub mod vmimage;

use clap::Parser;

use cli::{Cli, Command, SandboxCommand};

/// Run mbox with the process arguments; returns the exit status.
pub fn main() -> i32 {
    let cli = Cli::parse();
    let (result, hold_on_error) = match &cli.command {
        Command::List => (list::list().map(|()| 0), false),
        Command::Vm(cmd) => (commands::vm(cmd), false),
        Command::Vmimage(cmd) => (commands::vmimage(cmd), false),
        Command::Daemon(cmd) => (commands::daemon(cmd), false),
        Command::Config(cmd) => (commands::config(cmd), false),
        Command::Select(args) => (commands::select(args), true),
        Command::Connect(args) => (
            commands::connect(args),
            args.reconnect || args.hold_on_error,
        ),
        Command::Feature(cli::FeatureCommand::List) => {
            feature::list();
            (Ok(0), false)
        }
        Command::Repo(cmd) => (commands::repo(cmd), false),
        Command::Agent(cmd) => (commands::agent(cmd), false),
        Command::Provider(cmd) => (commands::provider(cmd), false),
        Command::Sandbox(SandboxCommand::BuildImage {
            agent,
            repo,
            features,
        }) => (commands::build_image(agent, repo, features), false),
        Command::Sandbox(SandboxCommand::Create(args)) => {
            (commands::sandbox_create(args), args.kitty_shell_window)
        }
    };
    match result {
        Ok(rc) => rc,
        Err(e) if e.is::<tui::Interrupted>() => 130,
        Err(e) => {
            eprintln!("mbox: {e:#}");
            if hold_on_error {
                exec::hold();
            }
            1
        }
    }
}
