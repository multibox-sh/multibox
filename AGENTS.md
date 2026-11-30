# multibox

`mbox` creates OpenShell sandboxes for coding agents, and VMs (krunkit or
qemu) that sandboxes can use as test fixtures. See README.md for what it
does, and `docs/development/` for plans (`epics/`) and ideas
(`future-work.md`).

## Layout

- `src/`: the `mbox` binary (host side, and the daemon that runs VMs)
- `client/`: the `mbox` client inside sandboxes, a separate crate built in
  the sandbox image; it shares `src/daemon/protocol.rs`
- `containers/sandbox/`: files embedded in sandbox images; the
  Containerfile and policy are generated from features (`src/feature.rs`)
- `providers/`: OpenShell provider profiles
- `dev/`: scripts for developing multibox

## Checks

What CI runs; all must pass:

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo fmt --check --manifest-path client/Cargo.toml
cargo clippy --all-targets --manifest-path client/Cargo.toml -- -D warnings
cargo test --manifest-path client/Cargo.toml
```

## In a multibox sandbox

If you're working on multibox inside a multibox sandbox, read
[docs/development/developing-in-a-sandbox.md](docs/development/developing-in-a-sandbox.md):
`/usr/local/bin/mbox` there is the sandbox's VM client, not the multibox
you're working on, and Linux-side work is tested in a Fedora dev VM.
