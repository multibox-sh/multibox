# MultiBox

MultiBox (`mbox` for short), is a collection of utilities for maintaining developer environments. These include:

- Sandboxes - isolated environments where an agent (or ocassionally a human) can work with protection against supply chain attacks or prompt injection stealing credentials.
- Toolboxes - non-isolated environments that let a developer work in an environment that is not the same as a host system (planned)
- Virtual Machines - full operating system environments. These are typically used for testing and experimentation - either by humans or agents (planned)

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
1. [OpenShell](https://github.com/NVIDIA/OpenShell) is used with the podman backend to run sandboxes.

## Installation

MultiBox is written in Rust. With a [Rust toolchain](https://rustup.rs/) installed:

```sh
cargo install --path .
```

This installs `mbox` into `~/.cargo/bin`. The sandbox container image files
(`containers/sandbox/`) are embedded in the binary; the image is rebuilt
automatically when they change.

## Usage

```sh
# Create a sandbox for a task (branch) in a project, running an agent
mbox sandbox create --claude linux-mcp-server/fix-the-bug
# ... or fill in the details in a form
mbox sandbox create -i

# Pick a sandbox and open it in kitty (see below)
mbox select --kitty
```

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

## Creating OpenShell profiles providers (manual)

Currently, OpenShell providers and profiles need to be manually created

```sh
# Make sure that ENMAAS_KEY and GITHUB_TOKEN exist in your environment. GITHUB_TOKEN should
# be a PAT restricted to only read and create pull requests in the project repository

openshell provider profile import --file providers/enmaas.yaml
openshell provider profile import --file providers/github-rw.yaml
openshell provider create --name enmaas --type enmaas --from-existing
openshell provider create --name github-linux-mcp-server --type github-rw --from-existing
```

If, say, ENMAAS_KEY changes, then:

```
openshell provider update --name enmaas --from-existing
```

to your ~/.ssh/config, direct ssh'ing to a vm as `ssh <name>.vm.test` is enabled.
