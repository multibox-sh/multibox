//! kitty remote control (`kitten @ ...`).

use std::collections::HashMap;
use std::path::Path;

use anyhow::{Context, Result};
use serde::Deserialize;

use crate::argv;
use crate::exec::run;

/// User var set on the window running `openshell sandbox connect`.
pub const CONNECT_VAR: &str = "sandbox";
/// User var set on the window running a shell in the sandbox.
pub const SHELL_VAR: &str = "sandbox_shell";
/// Layouts enabled for sandbox tabs; the first is the initial one.
pub const LAYOUTS: &[&str] = &["tall", "stack"];

#[derive(Debug, Deserialize)]
pub struct Window {
    pub id: u64,
    #[serde(default)]
    pub user_vars: HashMap<String, String>,
}

#[derive(Deserialize)]
struct OsWindow {
    #[serde(default)]
    tabs: Vec<Tab>,
}

#[derive(Deserialize)]
struct Tab {
    #[serde(default)]
    windows: Vec<Window>,
}

/// Every window from `kitten @ ls` output.
pub fn parse_windows(json: &str) -> Result<Vec<Window>> {
    let state: Vec<OsWindow> =
        serde_json::from_str(json).context("Can't parse 'kitten @ ls' output")?;
    Ok(state
        .into_iter()
        .flat_map(|o| o.tabs)
        .flat_map(|t| t.windows)
        .collect())
}

/// Map value of user var `var` -> window id (first match wins).
pub fn windows_by_var(windows: &[Window], var: &str) -> HashMap<String, u64> {
    let mut result = HashMap::new();
    for window in windows {
        if let Some(value) = window.user_vars.get(var) {
            result.entry(value.clone()).or_insert(window.id);
        }
    }
    result
}

pub struct Kitty<'a> {
    pub kitten: &'a Path,
}

impl Kitty<'_> {
    pub fn windows(&self) -> Result<Vec<Window>> {
        parse_windows(&run(&argv![self.kitten, "@", "ls"])?)
    }

    pub fn focus_window(&self, id: impl std::fmt::Display) -> Result<()> {
        run(&argv![
            self.kitten,
            "@",
            "focus-window",
            "--match",
            format!("id:{id}")
        ])?;
        Ok(())
    }

    /// Enable [`LAYOUTS`] in the tab matched by `tab_match` and switch to
    /// the first.
    pub fn set_layouts(&self, tab_match: &str) -> Result<()> {
        let mut args = argv![
            self.kitten,
            "@",
            "set-enabled-layouts",
            "--match",
            tab_match
        ];
        args.extend(LAYOUTS.iter().map(Into::into));
        run(&args)?;
        run(&argv![
            self.kitten,
            "@",
            "goto-layout",
            "--match",
            tab_match,
            LAYOUTS[0]
        ])?;
        Ok(())
    }

    /// Launch `cmd` in a new OS window labelled with `var=name`; returns
    /// the new window id.
    pub fn launch_os_window(
        &self,
        var: &str,
        name: &str,
        cmd: &[std::ffi::OsString],
    ) -> Result<String> {
        let mut args = argv![
            self.kitten,
            "@",
            "launch",
            "--type=os-window",
            format!("--var={var}={name}"),
            format!("--title={name}"),
        ];
        args.extend(cmd.iter().cloned());
        Ok(run(&args)?.trim().to_string())
    }

    /// Launch `cmd` as a new window in the tab matched by `tab_match`,
    /// without taking focus.
    pub fn launch_window(
        &self,
        tab_match: &str,
        var: &str,
        name: &str,
        cmd: &[std::ffi::OsString],
    ) -> Result<()> {
        let mut args = argv![
            self.kitten,
            "@",
            "launch",
            "--match",
            tab_match,
            "--type=window",
            "--keep-focus",
            format!("--var={var}={name}"),
            format!("--title={name}"),
        ];
        args.extend(cmd.iter().cloned());
        run(&args)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_index() {
        let windows = parse_windows(
            r#"[{"tabs": [{"windows": [
                    {"id": 1, "user_vars": {"sandbox": "mcp-a"}},
                    {"id": 2, "user_vars": {"sandbox_shell": "mcp-a"}},
                    {"id": 3}
                ]}]},
                {"tabs": [{"windows": [{"id": 4, "user_vars": {"sandbox": "mcp-a"}}]}]}]"#,
        )
        .unwrap();
        assert_eq!(windows.len(), 4);
        let connect = windows_by_var(&windows, CONNECT_VAR);
        assert_eq!(connect.get("mcp-a"), Some(&1));
        let shell = windows_by_var(&windows, SHELL_VAR);
        assert_eq!(shell.get("mcp-a"), Some(&2));
    }
}
