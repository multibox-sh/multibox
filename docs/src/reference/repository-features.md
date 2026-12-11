# Repository Features

A sandbox's container image and its OpenShell network policy are generated from a set of
_features_. A feature can add packages and setup steps to the image, rules to the network
policy (for example, access to a package registry for the tool it installs),
and hosts that the sandbox's [virtual machines](virtual-machines.md#vms-in-a-sandbox) may reach.

Features are normally given when [adding a repository](repositories.md#repo-add), since
they describe what's needed to work on that repository. They can also be added for a single
sandbox with [`sandbox create --feature`](sandboxes.md#sandbox-create).

## Commands

<div class="cli-docs">

### `feature list` {#feature-list}

List the available features, with their descriptions, and whether each is a default.

```
mbox feature list
```

</div>

## Available features

The catalog of features is built into `mbox`:

| Feature                     | Default | Provides                                                                                                   |
| --------------------------- | ------- | ---------------------------------------------------------------------------------------------------------- |
| `tool:baseutils`            | yes     | `jq`, `python3`, `diffutils`, and `less`                                                                   |
| `tool:make`                 |         | `make`                                                                                                     |
| `tool:rsync`                |         | `rsync`                                                                                                    |
| `tool:shellcheck`           |         | ShellCheck, for linting shell scripts                                                                      |
| `tool:node`                 |         | Node.js 24, with access to the npm registry                                                                |
| `tool:uv`                   |         | Python and `uv`, with access to PyPI, Python downloads, and `uv`'s Python builds on GitHub                 |
| `tool:rust`                 |         | Rust (Fedora's `cargo`, `rustc`, `clippy`, `rustfmt`), with access to crates.io                            |
| `tool:tuicr`                | yes     | [`tuicr`](https://tuicr.dev), for reviewing the agent's changes                              |
| `agent:claude-code`         |         | Claude Code, with access to the hosts it uses                                                              |
| `agent:codex`               |         | Codex                                                                                                      |
| `docs:agents`               |         | Read Codex and Claude Code documentation                                                                   |
| `vm-egress:rhel`            | yes     | VMs can reach Red Hat registration (`subscription.rhsm.redhat.com`) and the RHEL CDN (`cdn.redhat.com`)    |
| `vm-egress:crates.io`       |         | VMs can reach crates.io                                                                                    |
| `vm-egress:fedora-registry` |         | VMs can reach Fedora's container registry (`registry.fedoraproject.org`)                                   |
| `vm-egress:openshell`       |         | VMs can reach OpenShell's container images on `quay.io`                                                    |

The `agent:` features aren't given directly: a sandbox gets the one for its [agent's](agents.md) type.

## A sandbox's features

A sandbox gets, in addition to what every sandbox has:

- its repository's features
- the default features, unless `--no-default-features` is given to `sandbox create`
- the feature for its agent's type (`agent:claude-code` or `agent:codex`; none with `--no-agent`)
- any features given with `sandbox create --feature`

The order in which features are listed doesn't matter.

Every sandbox, whatever its features, has `git` and `gh` with access to its repository on
GitHub, the in-sandbox `mbox` client for managing its VMs, `ssh`, and `gvproxy`
(which networks its VMs).

## Agent documentation

Add `docs:agents` to the repository's features or pass
`--feature docs:agents` when creating a sandbox. The feature allows programs
in the sandbox to send HTTPS `GET` and `HEAD` requests under `/docs/` on
`learn.chatgpt.com` and `code.claude.com`.

```sh
curl -fsS 'https://learn.chatgpt.com/docs/developer-commands.md?surface=cli'
curl -fsS https://learn.chatgpt.com/docs/auth.md
curl -fsS https://code.claude.com/docs/en/cli-reference.md
curl -fsS https://code.claude.com/docs/en/authentication.md
```

Each host provides a Markdown index at `/docs/llms.txt`. With this feature
enabled, the sandbox's `AGENTS.md` or `CLAUDE.md` links to both indexes.

## VM egress

A sandbox's VMs can only reach the hosts given by its `vm-egress:` features, plus
the Fedora mirror if `fedora.mirror` is [configured](configuration.md). Their traffic leaves
through a `gvproxy` process in the sandbox, so the sandbox's network policy applies to it
(see [VMs in a sandbox](virtual-machines.md#vms-in-a-sandbox)). Connections are allowed by
host name, on port 443, without inspecting the TLS traffic.

## Images

Sandbox images are built with `podman`, on top of `registry.fedoraproject.org/fedora:latest`,
and named `mbox-<repo>-<agent>`, where `<agent>` is the agent's type, `claude-code` or `codex`,
or `none` for sandboxes created with `--no-agent` (and `<repo>` is `none` for sandboxes
created with `--no-repo`).

When a sandbox is created, its image is rebuilt if its contents would be different: if the
features have changed, or if a new version of `mbox` has changed the files that go into it.
[`mbox sandbox build-image`](sandboxes.md#sandbox-build-image) does this ahead of time.
Since all of a repository's sandboxes with the same type of agent share an image name,
creating a sandbox with extra `--feature`s rebuilds the image, and so does the next sandbox
created without them.

If `fedora.mirror` is set, image builds install packages from that mirror.

## Files

`~/.local/share/multibox/build/<image>/`
: The build context the image was last built from, including the generated `Containerfile`.

`~/.local/share/multibox/policies/<sandbox>.yaml`
: The OpenShell network policy generated for each sandbox.

## See also

[Repositories](repositories.md), [Sandboxes](sandboxes.md),
[Virtual Machines](virtual-machines.md#vms-in-a-sandbox)
