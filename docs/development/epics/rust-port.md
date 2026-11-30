# Rust port

Plan for replacing the stdlib-only Python `mbox` script with a Rust binary,
keeping feature parity while moving toward the CLI shape in
`cli-map.md` (since merged into [future-work.md](../future-work.md)).

## Status

Steps 1–5 are done and the Python script has been removed. Remaining: manual
parity testing of `select --kitty` and a real `sandbox create` (including the
first image rebuild, which happens once because existing images lack the
context-hash label).

## Original functionality (ported)

- `select --kitty` — curses menu of sandboxes (`openshell sandbox list -o json`,
  paginated). Shows phase/created time, marks sandboxes with an open kitty
  window (●), dims non-Ready ones. Enter focuses the existing kitty window
  (user var `sandbox` / `sandbox_shell`) or opens a new OS window running
  `openshell sandbox connect` plus an `exec -- /bin/bash` window, tall/stack
  layouts. `n` opens the create form.
- Create form — project / task slug / client / buttons, live slug validation,
  19-character sandbox name limit (OpenShell bug).
- `create` — rebuild `<project>-openshell` image if stale, read git
  user.name/email, `exec openshell sandbox create` with providers, env vars and
  the entrypoint.
- `create --kitty-shell-window` (internal) — run the create as a child while a
  thread polls for Ready and then adds the shell window.
- Errors print as `mbox: …`; popup contexts hold the window open on error;
  Ctrl-C exits 130.

## Decisions

- **CLI shape**: move to the new shape now, no compatibility alias:
  - `mbox sandbox create [-i] [--claude|--codex|--bare] <project>/<task>`
  - `mbox select --kitty`
- **Container files are embedded** in the binary (`include_str!`). Builds
  write them to a temporary directory; staleness is detected by a
  `mbox.context-hash=<sha256>` image label rather than mtimes. (A more
  flexible system for creating containers will be needed later.)
- **git identity** comes from global git config (Python used
  `git -C <script dir>`, which also picked up repo-local config by accident).
- Single crate (lib + `mbox` bin) for now; split into a workspace when the VM
  daemon arrives. No async runtime yet — plain threads and `std::process`.

## Layout

```
Cargo.toml
src/main.rs          # entry: parse, error → "mbox: …", hold-on-error, exit codes
src/cli.rs           # clap derive definitions
src/exec.rs          # find_exe (PATH + fallback dirs), run(), hold()
src/project.rs       # PROJECTS, Client, Spec + validation
src/openshell.rs     # sandbox list (paginated), create command builder
src/kitty.rs         # `kitten @ ls` model, windows_by_var, launch/focus/layouts
src/image.rs         # embedded build context, hash label, podman build
src/sandbox.rs       # create flow incl. ready-poll thread
src/tui/             # ratatui select menu + create form
containers/sandbox/  # Containerfile, bashrc, entrypoint.sh, policy.yaml
providers/           # OpenShell provider profiles (enmaas, github-rw, codex-api)
```

## Crates

clap (derive), serde + serde_json, ratatui + crossterm, anyhow, which, shlex,
sha2, tempfile.

## Steps

1. Scaffolding: Cargo project, `.gitignore`, move container files and
   provider profiles, CI (fmt/clippy/test on Linux and macOS).
2. Pure core with unit tests: Spec validation, JSON models and parsing,
   command builders returning argument vectors.
3. Non-interactive `mbox sandbox create`.
4. TUI: form and menu as key-handling state machines separate from rendering;
   restore the terminal before launching/exec'ing.
5. Kitty integration and `select --kitty`, ready-poll thread, hold-on-error.
6. Manual parity testing on macOS/Linux; remove the Python script; update
   README and future-work.

## Incidental fixes

- `entrypoint.sh`: `print` → `echo` in the unknown-client branch (done).
- `github-rw.yaml`: duplicate `discovery:` key (done).
- Open question: the `claude` branch of `entrypoint.sh` doesn't `exec`.
