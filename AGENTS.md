# multibox

`mbox` creates OpenShell sandboxes for coding agents, and VMs (krunkit or
qemu) that sandboxes can use as test fixtures. See the user documentation
in `docs/src/` (an mdbook, published at https://multibox.sh/docs/) for what
it does, and `docs/development/` for plans (`epics/`) and ideas
(`future-work.md`).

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
ahead of the code, the difference is in `docs/development/future-work.md`,
marked (v0.2).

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
