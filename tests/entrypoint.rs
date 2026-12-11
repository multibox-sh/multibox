//! Tests for the sandbox entrypoint (`containers/sandbox/entrypoint.sh`):
//! it's run with a home directory of its own, and stubs for the programs
//! it runs (`claude`, `codex`, `git`, `gh`), which record how they were
//! run in a log. The menu after the agent (or shell) exits reads keys
//! from the input it's given, and the end of the input ends the run.
//!
//! Linux only: the entrypoint runs in a Fedora image, and macOS's bash 3.2
//! treats empty arrays under `set -u` differently.
#![cfg(target_os = "linux")]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// A fake sandbox: a home directory, stubs and their log.
struct Sandbox {
    tmp: tempfile::TempDir,
}

/// What a run of the entrypoint did.
struct Run {
    success: bool,
    stdout: String,
    stderr: String,
    /// What the stubs recorded: a line per run, `<name> <args...>`, then
    /// the variables they were given (`  VAR=value`, if set) and the
    /// directory they ran in (`  cwd=<relative to home>`).
    log: String,
}

/// A stub that records how it was run, then runs `body`.
fn stub(vars: &[&str], body: &str) -> String {
    let mut text = String::from(
        "#!/bin/sh\n\
         {\n  printf '%s' \"${0##*/}\"\n  for a in \"$@\"; do printf ' %s' \"$a\"; done\n  printf '\\n'\n\
         } >> \"$STUB_LOG\"\n",
    );
    for var in vars {
        text.push_str(&format!(
            "if [ -n \"${{{var}+x}}\" ]; then echo \"  {var}=${var}\" >> \"$STUB_LOG\"; fi\n"
        ));
    }
    text.push_str(&format!(
        "echo \"  cwd=${{PWD#$HOME}}\" >> \"$STUB_LOG\"\n{body}\nexit 0\n"
    ));
    text
}

const CLAUDE_VARS: &[&str] = &[
    "ANTHROPIC_BASE_URL",
    "ANTHROPIC_API_KEY",
    "CLAUDE_CODE_ENABLE_GATEWAY_MODEL_DISCOVERY",
];

/// Codex is logged in once `codex login --device-auth` has run (which
/// fails if `$HOME/login-fails` exists).
const CODEX: &str = r#"case "$1 $2" in
    "login status") [ -f "$HOME/.codex/auth.json" ]; exit ;;
    "login --device-auth")
        [ -f "$HOME/login-fails" ] && exit 1
        mkdir -p "$HOME/.codex" && touch "$HOME/.codex/auth.json" ;;
esac"#;

/// `git clone <url>` makes the repository's directory.
const GIT: &str = r#"if [ "$1" = clone ]; then d=${2##*/}; mkdir "${d%.git}"; fi"#;

impl Sandbox {
    fn new() -> Sandbox {
        let sandbox = Sandbox {
            tmp: tempfile::tempdir().unwrap(),
        };
        std::fs::create_dir_all(sandbox.home()).unwrap();
        std::fs::create_dir_all(sandbox.bin()).unwrap();
        std::fs::write(sandbox.home().join(".bashrc"), "").unwrap();
        for (name, vars, body) in [
            ("claude", CLAUDE_VARS, ""),
            ("codex", &[][..], CODEX),
            ("git", &[], GIT),
            ("gh", &[], ""),
        ] {
            let path = sandbox.bin().join(name);
            std::fs::write(&path, stub(vars, body)).unwrap();
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        sandbox
    }

    fn home(&self) -> PathBuf {
        self.tmp.path().join("home")
    }

    fn bin(&self) -> PathBuf {
        self.tmp.path().join("bin")
    }

    fn log(&self) -> PathBuf {
        self.tmp.path().join("log")
    }

    /// Run the entrypoint with `args`, in an environment of just `env`
    /// (beyond the basics), as OpenShell starts it: in the home directory,
    /// with no input.
    fn run(&self, env: &[(&str, &str)], args: &[&str]) -> Run {
        self.run_with_input(env, args, "")
    }

    /// [`Sandbox::run`], with `input` (keys for the menu, and input for the
    /// shells it starts).
    fn run_with_input(&self, env: &[(&str, &str)], args: &[&str], input: &str) -> Run {
        let entrypoint =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("containers/sandbox/entrypoint.sh");
        let _ = std::fs::remove_file(self.log());
        let path = format!("{}:/usr/bin:/bin", self.bin().display());
        let mut child = Command::new("bash")
            .arg(entrypoint)
            .args(args)
            .env_clear()
            .env("HOME", self.home())
            .env("PATH", path)
            .env("STUB_LOG", self.log())
            .env("SBOX_REPO", "")
            .env("SBOX_TASK", "task")
            .env("SBOX_AGENT", "")
            .env("SBOX_INFERENCE", "")
            .envs(env.iter().copied())
            .current_dir(self.home())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // Dropped once written: the end of the input.
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(input.as_bytes()).unwrap();
        drop(stdin);
        let output = child.wait_with_output().unwrap();
        Run {
            success: output.status.success(),
            stdout: String::from_utf8_lossy(&output.stdout).into(),
            stderr: String::from_utf8_lossy(&output.stderr).into(),
            log: std::fs::read_to_string(self.log()).unwrap_or_default(),
        }
    }

    fn codex_config(&self) -> Option<String> {
        std::fs::read_to_string(self.home().join(".codex/config.toml")).ok()
    }
}

#[test]
fn no_agent() {
    let sandbox = Sandbox::new();
    // A shell, given the entrypoint's arguments.
    let run = sandbox.run(&[], &["-c", "echo a shell"]);
    assert!(run.success, "{}", run.stderr);
    assert_eq!(run.stdout, "a shell\n");
    assert_eq!(run.log, "");
    assert!(run.stderr.contains("The shell exited"), "{}", run.stderr);

    // Once it exits, Enter starts another (without the arguments); other
    // keys don't.
    let input = "x\necho another shell\n";
    let run = sandbox.run_with_input(&[], &["-c", "echo a shell"], input);
    assert!(run.success, "{}", run.stderr);
    assert_eq!(run.stdout, "a shell\nanother shell\n");
}

#[test]
fn menu() {
    let sandbox = Sandbox::new();
    let env = [("SBOX_AGENT", "claude-code")];
    // Enter and c continue the conversation, n starts a new one, other keys
    // show the menu again, and s starts a shell (which reads the rest).
    let input = "\ncnxsecho in a shell\n";
    let run = sandbox.run_with_input(&env, &["--model", "m"], input);
    assert!(run.success, "{}", run.stderr);
    assert_eq!(
        run.log,
        "claude --permission-mode auto --model m\n  cwd=\n\
         claude --permission-mode auto --continue --model m\n  cwd=\n\
         claude --permission-mode auto --continue --model m\n  cwd=\n\
         claude --permission-mode auto --model m\n  cwd=\n"
    );
    assert_eq!(run.stdout, "in a shell\n");
    assert_eq!(run.stderr.matches("Claude Code exited").count(), 6);
}

#[test]
fn claude_code() {
    let claude = |inference: &str, extra: &[(&str, &str)]| {
        let sandbox = Sandbox::new();
        let mut env = vec![("SBOX_AGENT", "claude-code"), ("SBOX_INFERENCE", inference)];
        env.extend(extra);
        sandbox.run(&env, &[])
    };

    let run = claude("redhat-enmaas", &[("ENMAAS_ANTHROPIC_KEY", "enmaas-key")]);
    assert!(run.success, "{}", run.stderr);
    assert_eq!(
        run.log,
        "claude --permission-mode auto\n\
         \x20 ANTHROPIC_BASE_URL=https://api.enmaas.devshift.net\n\
         \x20 ANTHROPIC_API_KEY=enmaas-key\n\
         \x20 CLAUDE_CODE_ENABLE_GATEWAY_MODEL_DISCOVERY=1\n\
         \x20 cwd=\n"
    );

    // The provider sets ANTHROPIC_API_KEY itself.
    let run = claude(
        "anthropic-api-key",
        &[("ANTHROPIC_API_KEY", "anthropic-key")],
    );
    assert!(run.success, "{}", run.stderr);
    assert_eq!(
        run.log,
        "claude --permission-mode auto\n  ANTHROPIC_API_KEY=anthropic-key\n  cwd=\n"
    );

    // No provider: Claude Code logs in itself.
    let run = claude("", &[]);
    assert!(run.success, "{}", run.stderr);
    assert_eq!(run.log, "claude --permission-mode auto\n  cwd=\n");

    // A provider type Claude Code can't use gets a shell.
    let run = claude("openai-api-key", &[]);
    assert!(run.success, "{}", run.stderr);
    assert!(run.stderr.contains("doesn't support"), "{}", run.stderr);
    assert_eq!(run.log, "");
}

#[test]
fn menu_skips_escape_sequences() {
    let sandbox = Sandbox::new();
    let env = [("SBOX_AGENT", "claude-code")];
    // A terminal's replies to the agent's queries (as kitty sends them when
    // OpenShell replays the output on attaching), which hold letters that
    // are choices, then n.
    let replies = "\x1bP>|kitty(0.51.0)\x1b\\\x1b[?0u\
                   \x1b]7501;?:states=idle,working,done:kinds=permission,question\x1b\\\
                   \x1b[?62;52;c\x1b[?2026;2$y\x1b_Gi=31;OK\x1b\\\x1b[6;20;9t\
                   \x1b]11;rgb:0000/0000/0000\x07";
    let run = sandbox.run_with_input(&env, &[], &format!("{replies}n"));
    assert!(run.success, "{}", run.stderr);
    assert_eq!(
        run.log,
        "claude --permission-mode auto\n  cwd=\n\
         claude --permission-mode auto\n  cwd=\n"
    );
    assert_eq!(run.stdout, "");
    assert_eq!(run.stderr.matches("Claude Code exited").count(), 2);
}

#[test]
fn codex_with_a_provider() {
    for (inference, base_url, key_var) in [
        (
            "redhat-enmaas",
            "https://api.enmaas.devshift.net/v1",
            "ENMAAS_KEY",
        ),
        (
            "openai-api-key",
            "https://api.openai.com/v1",
            "OPENAI_API_KEY",
        ),
    ] {
        let sandbox = Sandbox::new();
        let env = [("SBOX_AGENT", "codex"), ("SBOX_INFERENCE", inference)];
        let run = sandbox.run(&env, &[]);
        assert!(run.success, "{}", run.stderr);
        assert_eq!(
            run.log,
            "codex --no-daemon --dangerously-bypass-approvals-and-sandbox\n  cwd=\n"
        );
        let config = sandbox.codex_config().unwrap();
        assert!(
            config.contains(&format!("model_provider = \"{inference}\"")),
            "{config}"
        );
        assert!(
            config.contains(&format!("base_url = \"{base_url}\"")),
            "{config}"
        );
        assert!(
            config.contains(&format!("env_key = \"{key_var}\"")),
            "{config}"
        );
    }

    // A provider type Codex can't use gets a shell.
    let sandbox = Sandbox::new();
    let env = [
        ("SBOX_AGENT", "codex"),
        ("SBOX_INFERENCE", "anthropic-api-key"),
    ];
    let run = sandbox.run(&env, &[]);
    assert!(run.stderr.contains("doesn't support"), "{}", run.stderr);
    assert_eq!(run.log, "");
    assert_eq!(sandbox.codex_config(), None);
}

#[test]
fn codex_login() {
    let sandbox = Sandbox::new();
    let env = [("SBOX_AGENT", "codex")];

    // Not logged in: a device code login, then Codex, with no provider
    // configured.
    let run = sandbox.run(&env, &[]);
    assert!(run.success, "{}", run.stderr);
    assert_eq!(
        run.log,
        "codex login status\n  cwd=\n\
         codex login --device-auth\n  cwd=\n\
         codex --no-daemon --dangerously-bypass-approvals-and-sandbox\n  cwd=\n"
    );
    assert_eq!(sandbox.codex_config(), None);

    // Logged in: straight to Codex (continuing).
    let run = sandbox.run(&env, &[]);
    assert_eq!(
        run.log,
        "codex login status\n  cwd=\n\
         codex --no-daemon --dangerously-bypass-approvals-and-sandbox resume --last\n  cwd=\n"
    );

    // A failed login gets the menu, where starting Codex tries again.
    let sandbox = Sandbox::new();
    std::fs::write(sandbox.home().join("login-fails"), "").unwrap();
    let run = sandbox.run_with_input(&env, &[], "c");
    assert!(run.success, "{}", run.stderr);
    assert!(run.stderr.contains("couldn't log in"), "{}", run.stderr);
    assert!(!run.log.contains("bypass"), "{}", run.log);
    assert_eq!(run.log.matches("codex login --device-auth").count(), 2);
}

#[test]
fn resuming() {
    let sandbox = Sandbox::new();
    let env = [("SBOX_AGENT", "claude-code")];
    let run = sandbox.run(&env, &["--model", "m"]);
    assert!(run.success, "{}", run.stderr);
    assert!(
        run.log
            .starts_with("claude --permission-mode auto --model m\n")
    );
    // Started before: the conversation is continued.
    let run = sandbox.run(&env, &["--model", "m"]);
    assert!(
        run.log
            .starts_with("claude --permission-mode auto --continue --model m\n"),
        "{}",
        run.log
    );
}

#[test]
fn repository() {
    let sandbox = Sandbox::new();
    let env = [
        ("SBOX_AGENT", "claude-code"),
        ("SBOX_REPO", "https://github.com/o/proj.git"),
        ("SBOX_TASK", "fix-it"),
    ];
    // Cloned, on a new branch for the task, with the agent in it.
    let run = sandbox.run(&env, &[]);
    assert!(run.success, "{}", run.stderr);
    assert_eq!(
        run.log,
        "gh auth setup-git\n  cwd=\n\
         git clone https://github.com/o/proj.git\n  cwd=\n\
         git checkout -b fix-it origin/HEAD\n  cwd=/proj\n\
         claude --permission-mode auto\n  cwd=/proj\n"
    );
    // Already cloned: the agent continues in it.
    let run = sandbox.run(&env, &[]);
    assert_eq!(
        run.log,
        "claude --permission-mode auto --continue\n  cwd=/proj\n"
    );
}

#[test]
fn unknown_agent() {
    // A shell, rather than exiting.
    let run = Sandbox::new().run(&[("SBOX_AGENT", "nope")], &["-c", "echo a shell"]);
    assert!(run.success, "{}", run.stderr);
    assert!(
        run.stderr.contains("Unknown $SBOX_AGENT value: nope"),
        "{}",
        run.stderr
    );
    assert_eq!(run.stdout, "a shell\n");
}
