//! MultiBox: utilities for maintaining developer environments.

pub mod cli;
pub mod commands;
pub mod exec;
pub mod image;
pub mod kitty;
pub mod openshell;
pub mod project;
pub mod sandbox;
pub mod tui;

use clap::Parser;

use cli::{Cli, Command, SandboxCommand};

/// Run mbox with the process arguments; returns the exit status.
pub fn main() -> i32 {
    let cli = Cli::parse();
    let (result, hold_on_error) = match &cli.command {
        Command::Select(args) => (commands::select(args), true),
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
