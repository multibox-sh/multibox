# multibox

`mbox` creates OpenShell sandboxes for coding agents, and VMs (krunkit or
qemu) that sandboxes can use as test fixtures. See the user documentation
in `docs/src/` (an mdbook, published at https://multibox.sh/docs/) for what
it does, and `docs/development/` for notes on developing multibox.
Planned work is in GitHub issues
(https://github.com/multibox-sh/multibox/issues); see `CONTRIBUTING.md` for
how larger features are planned.

## Layout

- `src/`: the `mbox` binary (host side, and the daemon that runs VMs)
- `client/`: the `mbox` client inside sandboxes, a separate crate built in
  the sandbox image; it shares `src/daemon/protocol.rs`
- `containers/sandbox/`: files embedded in sandbox images; the
  Containerfile and policy are generated from features (`src/feature.rs`)
- `providers/`: OpenShell provider profiles
- `dev/`: scripts for developing multibox
- `docs/`: the documentation (`docs/src/`, built with `mdbook build docs`
  into `web/docs/`), and development docs (`docs/development/`)
- `web/`: the multibox.sh website, published to GitHub Pages with the
  documentation

## Documentation

The reference chapters (`docs/src/reference/`) describe the code as it is:
when changing a command, its options or its behavior, update them too.
`cargo test` checks that every command, argument and option has an entry
there. The other chapters describe the next release, v0.2; where they get
ahead of the code, the difference is in GitHub issues in the v0.2
milestone.

Use `Proposal` for the local object in code, including protocol types and
messages. In user docs, introduce it as a *pull request proposal*, then use
*proposal*. Use *pull request* (PR) for the GitHub object created or updated
when a proposal is filed. GitLab calls its remote object a *merge request*.

`docs/development/architecture.md` is a high-level overview of the
components, filesystem layout and concurrency; keep it up to date when
changing any of those.

## Checks

What CI runs; all must pass:

```sh
git ls-files -z -- '*.sh' | xargs -0 shellcheck --
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo fmt --check --manifest-path client/Cargo.toml
cargo clippy --all-targets --manifest-path client/Cargo.toml -- -D warnings
cargo test --manifest-path client/Cargo.toml
```

## Conventions

Beyond ordinary good Rust practice:

### Code

- Sandboxes are untrusted. Everything the daemon gets from one (requests,
  names, the token line, frames) may be hostile: bound what's read, and keep
  each sandbox to its own VMs.
- Sandbox policy (features' `policy` and `vm_egress`) should allow as
  little as works. Loosening, such as `tls: skip`, gets a comment saying why.
- Pre-1.0, there's no compatibility to keep: existing sandboxes may need
  recreating (their client was built from older sources), and config keys
  and feature names can change. Don't add migration code. Do bump
  `PROTOCOL_VERSION` on incompatible protocol changes, so mismatches fail
  clearly.
- Blocking I/O and threads, no async runtime. New dependencies need a
  reason; the client crate, rebuilt in every sandbox image, especially so.
- Run external programs with the helpers in `src/exec.rs` (`argv!`,
  `command`), and use `exec::quote` for anything passed to a shell.
- macOS and Linux are both supported: keep platform-specific code behind
  `cfg` or the VM backends, and don't break one platform while changing
  the other.
- Comments document the code as it is, not what was fixed.
- Write for someone browsing the code. A reader should be able to skim a file
  to find the part they need, then understand its purpose and the assumptions
  it relies on without reading the whole file first.

### Commits and pull requests

- Independently reviewable steps of a larger plan go in separate PRs
  (stacked pull requests, if they don't separate cleanly).
- Within a PR, a commit restructures code, adds a feature, or fixes a bug;
  don't combine these.
- Don't leave code ugly or hacky just to keep a PR small, but don't do a
  big restructure just to make things a bit tidier.
- Commit messages say what was wrong, and why, and what was done about it.
  Alternatives considered and testing done go in the PR description, if
  anywhere.
- Commits written with an agent get an `Assisted-by: <agent> (<model>)`
  trailer, e.g. `Assisted-by: Claude Code (Claude Opus 5.5)`, instead of
  `Co-Authored-By`.

## In a multibox sandbox

If you're working on multibox inside a multibox sandbox, read
[docs/development/developing-in-a-sandbox.md](docs/development/developing-in-a-sandbox.md):
`/usr/local/bin/mbox` there is the sandbox's VM client, not the multibox
you're working on, and Linux-side work is tested in a Fedora dev VM.
