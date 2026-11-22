//! Implementations of the subcommands.

use std::collections::HashSet;
use std::io::IsTerminal;

use anyhow::{Context, Result, anyhow, bail};

use crate::argv;
use crate::cli::{CreateArgs, SelectArgs};
use crate::exec::find_exe;
use crate::kitty::{CONNECT_VAR, Kitty, SHELL_VAR, windows_by_var};
use crate::openshell::{self, list_sandboxes};
use crate::project::{Spec, parse_target};
use crate::sandbox::{create_sandbox, existing_names};
use crate::tui::{self, select::MenuAction};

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
    let cmd = argv![
        exe,
        "sandbox",
        "create",
        "--kitty-shell-window",
        format!("--{client}"),
        spec.target()
    ];
    let window_id = kitty.launch_os_window(CONNECT_VAR, &spec.name(), &cmd)?;
    kitty.set_layouts(&format!("window_id:{window_id}"))
}

pub fn sandbox_create(args: &CreateArgs) -> Result<i32> {
    let mut spec = Spec {
        client: args.client.client(),
        ..Spec::default()
    };
    if let Some(target) = &args.target {
        (spec.project, spec.slug) = parse_target(target)?;
    }

    if args.interactive {
        if !(std::io::stdin().is_terminal() && std::io::stdout().is_terminal()) {
            bail!("--interactive needs a terminal");
        }
        let existing = existing_names(&find_exe("openshell")?)?;
        match tui::with_terminal(|t| tui::form::run(t, spec, existing))? {
            Some(s) => spec = s,
            None => return Ok(0),
        }
    } else if args.target.is_none() || spec.client.is_none() {
        bail!("Specify --claude, --codex or --bare and <project>/<task> (or use -i)");
    }

    create_sandbox(&spec, args.kitty_shell_window)
}
