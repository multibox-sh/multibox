## VMs

### central daemon for vm control

Have a Unix domain socket that you can connect to and make (jsonrpc?)
requests

### Detect whether the ssh config is set up

`mbox vm create` always suggests `ssh <slug>.mbox.test`, which only works
with the `Host *.mbox.test` block from the README in `~/.ssh/config`. It
could check (e.g. with `ssh -G <slug>.mbox.test`) and print the
`mbox@<ip>` form, or setup instructions, when it isn't.

### Host keys for VMs

`mbox vm ssh-proxy` hosts currently skip host key checking. If that turns
out to matter, mbox could record each VM's host key (e.g. from cloud-init's
output) and write a known_hosts file keyed by `<slug>.mbox.test`.

### VM's as Sandbox fixtures

Forward the control socket to VM's with a pre-minted credential that is
scoped to that VM. The sandbox can only create its own vms (though they are
visible to the host). When the sandbox is deleted, any VMs go with it.
See [attached-vms.md](attached-vms.md) for the design questions.

### Switch from vfkit to krunkit on MacOS

`vfkit` isn't very maintained any more

### Switch from libvirt to qemu-kvm or libkrun wrapper on Linux

If we already need an infrastructure to manage VM processes on MacOS, it's unclear that we get anything from using libvirt. Using qemu-kvm directly should work, or libkrun could be used (but krunkit is MacOS only.)

### Network isolation for VMs

VMs aren't very interesting without the ability to install packages in VMs,
but general network access complete ruins the openshell sandbox.

#### Easy but convoluted

- The sandbox starts an _in sandbox_ instance of gvfproxy and provides a
  connection to it to the central daemon.
- Outgoing networking connections from gvfproxy are handled by OpenShell's networking rules, which can be specifically bound to that binary.

#### Also convoluted

- We fork gvfproxy and add the ability to block outgoing network traffic, but redirect specific IP/ports on the internal network to host side services.
- We run a http proxy - could be general like iron-proxy or something specific like a proxy just for package installation - on the host as one of those services
- We configure the VM to use that proxy for package

### Proxy for RHEL packages

We care specifically about RHEL VMs, so they need to be able to install packages. We don't really want to just hand the sandbox an org ID and activation key.

- Goes against trying to shield credentials from the sandbox
- Potentially accumulate client registrations at a high tempo

We might also want to offer things like:

- Local caching of packages
- Ability to install from development repositories

### Non-RHEL VM images

Support Fedora, CentOS Stream, etc. The OS would be detected from the image
basename, with `--os` to override it. Only RHEL gets subscription
registration, and the libvirt os-variant mapping needs extending.

### Importing VM images from a URL

`mbox vmimage import [-d <description>] <image-name> <url>` downloads the
image with progress, hashing it as it goes, and records the URL.
`mbox vmimage update <image-name>` with no URL then re-downloads from the
recorded URL. That is useful for operating systems with stable download
URLs, but not for RHEL, whose portal links expire.

## Shell completion

`mbox completions <shell>` for bash/zsh, including dynamic completion of
box names (sandboxes, VMs) and image names, e.g. via clap_complete's
dynamic completion support.

## Random box names

An explicit flag, perhaps `--random-name`/`--rn`, to generate a slug such as
`bold-whisk` (mcpvm used adjective-utensil names) instead of requiring one.

## Toolboxes

Basic use case for a Toolbox is Fedora or RHEL development. The user is running on a Mac (though this could also replace Toolbx usage on Linux) and wants to perform a development task that requires native tooling.

This is _not_ a sandbox, because the developer needs Kerberos credentials, and perhaps SSH credentials as well, and the developer needs root level access within the container to do things like install build prerequisites. It's basically just a container.

The advantages of putting this into mbox:

- Make functionality available without installing something separate
- Task oriented management (if desired)
- Navigation / Terminal integration

### Questions

Are Toolboxes _persistant_ (user has a RHEL Developer Toolbox or Fedora 46 Toolbox) with home directory mounted - in the style of Toolbx. Or are they task oriented - forward in credentials, check out needed repositories, do a task, delete? Or both?

### Kerberos credential forwarding

### GitLab credential forwarding?

### SSH credential forwarding?

### Home directory mounting?

## Generic repository/project handling

```
mbox repo add https://github.com/rhel-lightspeed/linux-mcp-server
```

Do we provide a way for a repository to self-describe? To provide a Containerfile?

## Manage providers from within mbox

- Import provider profiles (and update them)
- Create providers for repositories, inference providers
  - Sandbox has attached repos, agents

## Non-EnMaas inference credentials

## Sandbox refinement

### Shell prompts

### Offer the best possible editor

Basic principle _humans don't write code_.
_But_ sometimes you still want an editor:

- To tweak a commit message
- To make docs/comments less AI
- To work on a long prompt

For users who aren't VI users, what do we offer?

#### Offer a friendly TUI

A TUI doesn't need to be esoteric like vim, or clunky like nano. But is there anything actually that fills that role? micro is probably a bit better than nano.

#### vscode forwarding

vscode.dev plus `code tunnnel` would work, but involves tunneling everything through Microsoft-controlled servers.

https://coder.com/docs/code-server doesn't support official marketplace.

#### custom Monaco-based editor

It probably isn't that hard to expose an editing HTTP endpoint out of the container, though suddenly we need to add a typescript/node dependencies ecosystem. The UI experience (pop up tab in your browser) is poor, _except_ in the dedicated GUI case (see below), when it would be slick.

## Terminal integration

### Global hotkey for GNOME

We can't do an above-everything popup (without a shell extension) but that doesn't
really matter very much since we're switching to Kitty anyways.

## Standing instructions

Have a way to have repository and global instructions that are inserted into agent context in every sandbox.

## Backups and archiving

Podman and OpenShell can be fragile and leave a sandbox in a broken state, possibly losing work. Do regular backups of agent sessions and repository state.

After completing a task, we might want to go back and look and the session or possibly resume it, even after the sandbox and underlying container have been deleted.

## MultiBox developed via MultiBox

MultiBox is challenging to fully develop within a sandbox. However, with VM fixtures, it seems possible to have an agent spin up a MultiBox instance. Are there things we could do (standard OS image, skills, etc) to make this more feasible. (Works for MultiBox on Linux, mac specific work can't be done this way.)

## Dedicated GUI

Electron + xterm.js + Monaco

## Flatpak

In theory, we _just_ need access to the podman socket and can bundle:

- openshell client
- qemu-kvm

## bootc based VMs

For doing system level work, an agent would sometimes like to build a new system image (or update it), then run it.
`bootc` might be a powerful way of doing that efficiently. systemd system extensions also could be used.

## Graphical VMs

To extend this to graphical work, could offer way for agents to screenshot/view/remote control a VM.
