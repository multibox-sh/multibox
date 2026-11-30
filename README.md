# MultiBox

MultiBox (`mbox` for short), is a collection of utilities for maintaining developer environments. These include:

- Sandboxes - isolated environments where an agent (or ocassionally a human) can work with protection against supply chain attacks or prompt injection stealing credentials.
- Toolboxes - non-isolated environments that let a developer work in an environment that is not the same as a host system (planned)
- Virtual Machines - full operating system environments. These are typically used for testing and experimentation - either by humans or agents

## Features:

- Task based sandbox creation - easily spin up a sandbox for a development task
- Terminal management for sandboxes - quickly launch a terminal with the agent conversation and a shell within the workbox
- Linux and MacOS feature parity - things should work the same on either system
- VM's as sandbox fixtures - a sandbox can create a VM, install packages into it

## Non-features and development limits

- Running remotely on something other than a laptop
- Autonomous agents triggered by things other than a user prompt
- We will not reinvent OpenShell, even if it causes friction
- We will not abstract across multiple container runtime backends or virtualization systems
- Windows support is currently out-of-scope

## Target audience

- Myself
- My immediate team working on [linux-mcp-server](https://github.com/rhel-lightspeed/linux-mcp-server)
- The broader rhel-lightspeed team
- Anybody at Red Hat or elsewhere who wants an opinionated, works-out-of-the-box to sandboxed local development

## Opinions:

MultiBox is opinionated

- Development should be done inside sandboxes with restricted access to developer credentials and limited access to the outside world. This is defense against prompt injection attacks agents and more importantly against supply chain attacks.
- Code is written by agents, not humans. We don't need to make it convenient for humans to write code.
- _However_, pull requests and commits are authored by humans and humans take responsibility for them.
- Complicated setups with agents orchestrating teams of other agents are unnecessary. One task, one PR, get it reviewed and landed, move on.

## Dependencies

1. [podman](https://podman.io/) is used as for running Containers, both on Linux and on MacOS
1. [OpenShell](https://github.com/ai-openshell/openshell) is used with the podman backend to run sandboxes.
1. VMs use [krunkit](https://github.com/containers/krunkit) and
   [gvproxy](https://github.com/containers/gvisor-tap-vsock) on MacOS, as installed with podman by the
   [podman installer](https://podman.io/) in `/opt/podman/bin` (Apple silicon, macOS 14 or newer;
   also `brew install qemu` for `qemu-img`). VMs can use qemu instead, experimentally
   (`mbox config set vm.backend qemu`; `brew install qemu`). On Linux, VMs use qemu with KVM and
   gvproxy (on Fedora: `dnf install qemu-system-aarch64-core edk2-aarch64 qemu-img gvisor-tap-vsock
   xorriso`, or `qemu-system-x86-core edk2-ovmf` on x86_64, which is untested). The mbox daemon has
   no systemd unit yet; it starts when needed.

## Installation

MultiBox is written in Rust. With a [Rust toolchain](https://rustup.rs/) installed:

```sh
cargo install --path .
```

This installs `mbox` into `~/.cargo/bin`. The files for sandbox images
(`containers/sandbox/`) are embedded in the binary; images are rebuilt
automatically when they change.

## Usage

```sh
# Add a repository to create sandboxes for; asks for a GitHub token for it
mbox repo add --prefix mcp --feature tool:uv --feature tool:node --feature tool:make \
    linux-mcp-server https://github.com/rhel-lightspeed/linux-mcp-server.git

# Create a sandbox for a task (branch) in a repository, running an agent
mbox sandbox create --claude linux-mcp-server/fix-the-bug
# ... or fill in the details in a form
mbox sandbox create -i
# ... or start it in the background, and connect later
mbox sandbox create --claude --detach linux-mcp-server/fix-the-bug
openshell sandbox connect mcp-fix-the-bug

# Pick a sandbox and open it in kitty (see below)
mbox select --kitty

# Create a RHEL VM (see "Virtual machines" below)
mbox vm create -i rhel-10.2 my-test

# List sandboxes and VMs
mbox list
```

## Sandbox images and policy

A sandbox's container image and its OpenShell network policy are generated
from a set of *features* (`mbox feature list`): tools like `tool:uv` or
`tool:rust` (packages, plus network access for their package registries),
the agent (`agent:claude`, `agent:codex`), and what the sandbox's VMs may
reach (`vm-egress:rhel`, ...). A sandbox gets its repository's features, the
defaults (`tool:less`, `tool:tuicr`, `vm-egress:rhel`; leave them out with
`--no-default-features`), its agent's, and any added with `--feature`.
Images are named `mbox-<repo>-<agent>`; the generated build context is
kept in `~/.local/share/multibox/build/<image>/`, and each sandbox's policy
in `~/.local/share/multibox/policies/<sandbox>.yaml`. When `fedora.mirror`
is set, image builds use the mirror, and VMs may reach it.

## Repositories

Repositories are configured in `~/.config/multibox/multibox.toml`
(`[repos.<name>]`) with `mbox repo add|list|set-features|set-credentials|delete`.
Each has a URL (GitHub only, for now), a prefix for its sandboxes' names
(`<prefix>-<task>`, at most 19 characters in all), and features. A new
sandbox clones the repository and creates its task branch from the default
branch.

A repository's GitHub token is only stored in an OpenShell provider,
`github-<repo>`, which its sandboxes get; `mbox repo add` (unless
`--no-credentials`) and `mbox repo set-credentials` ask for it. Use a
fine-grained personal access token for just that repository, with Contents
and Pull requests read/write: the `github-rw` provider profile
(`providers/github-rw.yaml`, imported automatically) lets the sandbox use it
for anything on github.com the token allows.

A repository can override the VM limits for its sandboxes, e.g.
`mbox config set repos.multibox.sandbox_vms.max_memory_mib 16384`.

`mbox sandbox create --no-repo --bare <name>` creates a sandbox without a
repository, named just `<name>`, with the default features and any given with
`--feature` (e.g. with `--no-default-features`, for testing multibox itself
inside a VM).

## Workflow

- Human writes a specification of a feature, in an GitHub issue, JIRA ticket, or simply a local markdown file
- Human creates a sandbox and runs code agent within sandbox
- Code agent reads description (from GitHub issue, JIRA ticket, or pasted in)
- Code agent produces a draft PR fixing issue
- Human tests and reviews the change _within the sandbox_. Reviews are done using tuicr.
- Code agent fixes up the change and files a PR
- **_ Security Boundary _** - the change isn't fully trusted
- Additional or the same human checks the change, approves it for CI
- CI runs
- Additional human reviews the change and merges it

## Terminal (Kitty) integration

It's pretty inevitable that there will be multiple development tasks going on. You will have multiple terminal windows that look much the same. Multibox comes with terminal integration for the "Kitty" terminal. (There's nothing inherent that requires Kitty here, but it's highly customizable and scriptable.)

Kitty needs to be set up for remote control - in your `~/.config/kitty/kitty.conf`

```
allow_remote_control socket-only
listen_on unix:/tmp/mykitty # MacOS
# listen_on unix:@mykitty # Linux
```

In the menu, Enter opens the selected sandbox (or focuses its existing windows), and `n` creates a new one.

Then set up a global keybinding. On MacOS, install [skhd](https://github.com/asmvik/skhd), and in your ~/.skhdrc

```
ctrl + shift - k : /opt/homebrew/bin/kitten @ --to "unix:$(echo /tmp/mykitty-*)" launch --type=os-panel --os-panel layer=top --os-panel edge=center-sized --os-panel lines=20 --os-panel columns=80  --os-panel focus-policy=on-demand --color background=#0000aa --color foreground=#ffffff mbox select --kitty
```

(If `~/.cargo/bin` isn't in the PATH kitty uses, give the full path to `mbox`.)

## Creating the inference provider (manual)

The inference provider still needs to be created by hand (repositories'
GitHub providers are created by `mbox repo`):

```sh
# Make sure that ENMAAS_KEY exists in your environment. The provider holds
# the key twice (OpenShell only places each credential one way): as a bearer
# token, and as x-api-key for the Anthropic API (Claude Code).
export ENMAAS_ANTHROPIC_KEY=$ENMAAS_KEY
openshell profile import --file providers/enmaas.yaml
openshell provider create --name enmaas --type enmaas --from-existing
```

If, say, ENMAAS_KEY changes, then:

```
ENMAAS_ANTHROPIC_KEY=$ENMAAS_KEY openshell provider update enmaas --from-existing
```

After changing `providers/enmaas.yaml`, update the gateway's copy: export it
(`openshell profile export enmaas`) to get its `resource_version`, add that
to a copy of the file, and `openshell profile update --file <copy> enmaas`.

## Virtual machines

VMs are created from RHEL KVM guest images, which you download from
https://access.redhat.com/downloads/content/rhel (the aarch64 image on Apple
Silicon Macs). VMs register with Red Hat using an
[activation key](https://console.redhat.com/insights/connector/activation-keys):

```sh
mbox config set rhel.org_id 1234567
mbox config set rhel.activation_key myuser-mbox

# Add the image under a name; --take moves the file instead of copying it.
# The description defaults to e.g. "RHEL 10.2 (aarch64)"; set one with -d.
mbox vmimage import --take rhel-10.2 ~/Downloads/rhel-10.2-aarch64-kvm.qcow2
# Later, point the name at a respun image
mbox vmimage update --take rhel-10.2 ~/Downloads/rhel-10.2-aarch64-kvm.qcow2
mbox vmimage list

mbox vm create -i rhel-10.2 my-test   # then: ssh my-test.mbox.test
# Defaults: 4 GiB of memory, 2 CPUs, a disk the image's size (10 GiB for RHEL)
mbox vm create -i rhel-10.2 --memory 8G --cpus 4 --disk-size 40G big-test
# Let the VM run VMs of its own (krunkit; M3 or later, macOS 15 or later)
mbox vm create -i rhel-10.2 --nested nested-test
# Change memory or CPUs; takes effect at the next start (or now, with --restart)
mbox vm set my-test --memory 6G --restart
mbox vm stop my-test
mbox vm start my-test
mbox vm restart my-test   # rebooting inside a krunkit VM stops it
mbox vm delete my-test
```

VMs can also be Fedora, from the Fedora Cloud "Generic" qcow2 image
(https://fedoraproject.org/cloud/download, the aarch64 one on Apple Silicon).
Fedora VMs aren't registered. By default dnf finds mirrors through
mirrormanager, as usual; set `fedora.mirror` to use one mirror instead (the
URL of its `linux` directory, containing `releases/` and `updates/`). A
sandbox's VMs need that, since they can only reach what the sandbox's policy
allows.

```sh
mbox vmimage import fedora-45 ~/Downloads/Fedora-Cloud-Base-Generic-45-1.4.aarch64.qcow2
mbox config set fedora.mirror https://dl.fedoraproject.org/pub/fedora/linux
mbox vm create -i fedora-45 my-fedora
```

VMs are run by the mbox daemon. `mbox daemon run` starts it in the
background, detached from the terminal and logging to
`~/.local/share/multibox/daemon.log`; `mbox vm` commands also start it when
it isn't running. Sandboxes can't start it, so start it before using VMs
from a sandbox. When the daemon exits, it shuts down all VMs. `mbox daemon
status` shows whether it is running, `mbox daemon stop` stops it (and the
VMs), and `mbox daemon run --foreground` runs it in the foreground, logging
to the terminal. After installing a new mbox, restart the daemon (`mbox
daemon stop`, then `mbox daemon run`); commands warn when the daemon is
from a different build.

Sandboxes can create and manage their own VMs. Inside the sandbox,
`mbox vmimage list`, `mbox vm create -i rhel-10.2 test1` and then
`ssh test1.mbox.test` work as on the host (see `containers/sandbox/instructions.md`, the template for the
agent's instructions). `mbox sandbox create` gives each sandbox a token, and the sandbox
reaches the daemon on TCP port 29348. A sandbox's VMs appear on the host as
`<vm>.<sandbox>` in `mbox list`, and can be stopped or deleted from the
host, but only connected to from inside the sandbox. Their network goes
through a gvproxy inside the sandbox, so they can only reach what the
sandbox's policy allows gvproxy (the `vm_egress` entry, from the `vm-egress:*`
features: by default, Red Hat registration and the RHEL CDN; plus the
Fedora mirror, if set), and not the host, the LAN or other VMs. While the daemon runs, it checks
every 30 seconds: a sandbox's VMs are stopped when the sandbox isn't
Ready, and deleted when the sandbox is deleted. Each sandbox is limited to 3 VMs, 8 GiB of memory across its
running VMs and 60 GiB of disk (allocated, so a large sparse disk only counts
as it fills up); change the limits with
`sandbox_vms.max_count`, `sandbox_vms.max_memory_mib` and
`sandbox_vms.max_disk_gib`.

To connect to VMs by name, add this to `~/.ssh/config`:

```
Host *.mbox.test
    User mbox
    ProxyCommand mbox vm ssh-proxy %h %p
    StrictHostKeyChecking no
    UserKnownHostsFile /dev/null
    LogLevel ERROR
```

(Give the full path to `mbox` if `~/.cargo/bin` isn't in ssh's PATH.) Then
`ssh my-test.mbox.test` connects to the VM, starting it if it is stopped.
Host keys are not managed: each VM has new ones, so checking is turned off
for these hosts.

The VM has a user `mbox`, with your `~/.ssh/id_ed25519.pub` (or
`id_rsa.pub`) as its authorized key, and passwordless sudo. Each VM has
its own private network (through its own gvproxy), so its address isn't
reachable from the host: connect through `mbox vm ssh-proxy`.

Configuration lives in `~/.config/multibox/multibox.toml`; images and VMs in
`~/.local/share/multibox/`. Image data stays around until no image or VM
uses it. The output of krunkit (or qemu) and gvproxy and the VM's
console are logged to `krunkit.log` (`qemu.log`), `gvproxy.log` and
`serial.log` in
`~/.local/share/multibox/vms/<name>/` (`serial.log` is started afresh on
each boot).
