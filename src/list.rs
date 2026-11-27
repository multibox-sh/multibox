//! `mbox list`: all boxes (sandboxes and VMs).

use anyhow::Result;

use crate::daemon::client;
use crate::daemon::protocol::{Request, VmInfo};
use crate::exec::find_exe;
use crate::openshell::list_sandboxes;
use crate::paths::Dirs;
use crate::vm;

/// Print rows as left-aligned columns (the first row is the header).
pub fn print_table<const N: usize>(rows: &[[String; N]]) {
    let mut widths = [0; N];
    for row in rows {
        for (w, cell) in widths.iter_mut().zip(row) {
            *w = (*w).max(cell.chars().count());
        }
    }
    for row in rows {
        let line: Vec<String> = row
            .iter()
            .zip(widths)
            .map(|(cell, w)| format!("{cell:<w$}"))
            .collect();
        println!("{}", line.join("  ").trim_end());
    }
}

/// All VMs (in a sandbox, the sandbox's VMs).
fn vms(dirs: &Dirs) -> Result<Vec<VmInfo>> {
    // Without the daemon, no VM is running; don't start it just to list.
    Ok(
        match client::try_request::<Vec<VmInfo>>(dirs, Request::List)? {
            Some(vms) => vms,
            None => vm::records(dirs)?
                .into_iter()
                .map(|rec| VmInfo {
                    slug: rec.slug,
                    state: "stopped".into(),
                    address: None,
                })
                .collect(),
        },
    )
}

/// `mbox vm list`
pub fn list_vms() -> Result<()> {
    let dirs = Dirs::from_env()?;
    let mut rows = vec![["NAME".to_string(), "STATE".into(), "ADDRESS".into()]];
    for vm in vms(&dirs)? {
        rows.push([vm.slug, vm.state, vm.address.unwrap_or_default()]);
    }
    if rows.len() == 1 {
        eprintln!("No VMs");
    } else {
        print_table(&rows);
    }
    Ok(())
}

pub fn list() -> Result<()> {
    let dirs = Dirs::from_env()?;
    let mut rows = vec![[
        "TYPE".to_string(),
        "NAME".into(),
        "STATE".into(),
        "ADDRESS".into(),
    ]];

    // In a sandbox, there are only the sandbox's VMs.
    if !client::is_remote() {
        match find_exe("openshell").and_then(|o| list_sandboxes(&o)) {
            Ok(sandboxes) => {
                for s in sandboxes {
                    rows.push(["sandbox".into(), s.name, s.phase, String::new()]);
                }
            }
            Err(e) => eprintln!("mbox: can't list sandboxes: {e:#}"),
        }
    }

    for vm in vms(&dirs)? {
        rows.push([
            "vm".into(),
            vm.slug,
            vm.state,
            vm.address.unwrap_or_default(),
        ]);
    }

    if rows.len() == 1 {
        eprintln!("No sandboxes or VMs");
    } else {
        print_table(&rows);
    }
    Ok(())
}
