//! Reading secrets (tokens, API keys) from the user.

use std::io::{BufRead, IsTerminal, Write};

use anyhow::{Context, Result, bail};

/// Read a secret from the terminal without echoing it (or a line from
/// stdin, if it isn't a terminal).
pub fn read_secret(prompt: &str) -> Result<String> {
    let stdin = std::io::stdin();
    let tty = stdin.is_terminal();
    if tty {
        eprint!("{prompt}");
        std::io::stderr().flush()?;
        let _ = std::process::Command::new("stty").arg("-echo").status();
    }
    let mut line = String::new();
    let result = stdin.lock().read_line(&mut line);
    if tty {
        let _ = std::process::Command::new("stty").arg("echo").status();
        eprintln!();
    }
    result.context("Can't read the secret")?;
    let secret = line.trim().to_string();
    if secret.is_empty() {
        bail!("Nothing given");
    }
    Ok(secret)
}
