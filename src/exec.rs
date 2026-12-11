//! Helpers for locating and running external programs.

use std::ffi::OsString;
use std::io::{BufRead, IsTerminal, Write};
use std::path::PathBuf;
use std::process::Command;

use anyhow::{Context, Result, bail};

/// Directories searched when a program isn't on PATH; processes launched
/// from global keybindings often don't have the full PATH.
const FALLBACK_DIRS: &[&str] = &[
    "/opt/homebrew/bin",
    "/usr/local/bin",
    "/opt/podman/bin",
    "/Applications/kitty.app/Contents/MacOS",
];

pub fn find_exe(name: &str) -> Result<PathBuf> {
    if let Ok(path) = which::which(name) {
        return Ok(path);
    }
    for dir in FALLBACK_DIRS {
        let candidate = PathBuf::from(dir).join(name);
        if is_executable(&candidate) {
            return Ok(candidate);
        }
    }
    bail!("Can't find '{name}' in PATH")
}

/// This program, for running mbox commands in other windows or processes.
pub fn mbox_exe() -> Result<PathBuf> {
    std::env::current_exe().context("Can't find the mbox executable")
}

fn is_executable(path: &std::path::Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// A command line: program followed by its arguments.
pub type Argv = Vec<OsString>;

/// Build an [`Argv`] from a mix of string-like values.
#[macro_export]
macro_rules! argv {
    ($($arg:expr),* $(,)?) => {{
        #[allow(clippy::useless_vec)]
        let argv: $crate::exec::Argv = vec![$(::std::ffi::OsString::from($arg)),*];
        argv
    }};
}

pub fn command(argv: &[OsString]) -> Command {
    let mut cmd = Command::new(&argv[0]);
    cmd.args(&argv[1..]);
    cmd
}

/// Quote `word` for a POSIX shell if needed (same rules as Python's
/// `shlex.quote`).
pub fn quote(word: &str) -> String {
    let safe = |c: char| c.is_alphanumeric() || "_@%+=:,./-".contains(c);
    if !word.is_empty() && word.chars().all(safe) {
        word.to_string()
    } else {
        format!("'{}'", word.replace('\'', "'\"'\"'"))
    }
}

/// Shell-quoted rendering of a command line, for messages.
pub fn display(argv: &[OsString]) -> String {
    argv.iter()
        .map(|a| quote(&a.to_string_lossy()))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Run a command, capturing output; returns stdout, or an error containing
/// stderr (or stdout) if it fails.
pub fn run(argv: &[OsString]) -> Result<String> {
    let program = argv[0].to_string_lossy();
    let output = command(argv)
        .output()
        .with_context(|| format!("Failed to run {program}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let msg = if stderr.trim().is_empty() {
            stdout.trim()
        } else {
            stderr.trim()
        };
        bail!("{} failed: {msg}", display(argv));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Run a command with its output going to the terminal; error if it fails.
pub fn run_visible(argv: &[OsString]) -> Result<()> {
    let program = argv[0].to_string_lossy();
    let status = command(argv)
        .status()
        .with_context(|| format!("Failed to run {program}"))?;
    if !status.success() {
        bail!("{} failed ({status})", display(argv));
    }
    Ok(())
}

/// Print a command line to stderr as `+ cmd`.
pub fn echo(argv: &[OsString]) {
    eprintln!("+ {}", display(argv));
}

/// Keep a popup/new window open so an error can be read.
pub fn hold() {
    if std::io::stdin().is_terminal() {
        print!("Press Enter to close...");
        let _ = std::io::stdout().flush();
        let _ = std::io::stdin().lock().read_line(&mut String::new());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_quotes() {
        assert_eq!(display(&argv!["echo", "a b", "c=d@e"]), "echo 'a b' c=d@e");
        assert_eq!(quote("it's"), "'it'\"'\"'s'");
        assert_eq!(quote(""), "''");
    }

    #[test]
    fn run_reports_stderr() {
        let err = run(&argv!["sh", "-c", "echo oops >&2; exit 3"]).unwrap_err();
        assert_eq!(
            err.to_string(),
            "sh -c 'echo oops >&2; exit 3' failed: oops"
        );
        assert_eq!(run(&argv!["echo", "hi"]).unwrap(), "hi\n");
    }
}
