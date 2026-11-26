//! `mbox list`: all boxes (sandboxes and VMs).

use anyhow::Result;

use crate::exec::find_exe;
use crate::openshell::list_sandboxes;
use crate::paths::Dirs;
use crate::vm::{self, VmState};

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

pub fn list() -> Result<()> {
    let dirs = Dirs::from_env()?;
    let mut rows = vec![[
        "TYPE".to_string(),
        "NAME".into(),
        "STATE".into(),
        "ADDRESS".into(),
    ]];

    match find_exe("openshell").and_then(|o| list_sandboxes(&o)) {
        Ok(sandboxes) => {
            for s in sandboxes {
                rows.push(["sandbox".into(), s.name, s.phase, String::new()]);
            }
        }
        Err(e) => eprintln!("mbox: can't list sandboxes: {e:#}"),
    }

    for rec in vm::records(&dirs)? {
        let (state, address) = match rec.backend.state(&dirs, &rec) {
            Ok(VmState::Running) => {
                let address = rec
                    .backend
                    .address(&dirs, &rec)
                    .ok()
                    .flatten()
                    .unwrap_or_default();
                (VmState::Running.to_string(), address)
            }
            Ok(state) => (state.to_string(), String::new()),
            Err(e) => (format!("error: {e:#}"), String::new()),
        };
        rows.push(["vm".into(), rec.slug, state, address]);
    }

    if rows.len() == 1 {
        eprintln!("No sandboxes or VMs");
    } else {
        print_table(&rows);
    }
    Ok(())
}
