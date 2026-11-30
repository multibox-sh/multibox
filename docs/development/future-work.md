## VMs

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
See [attached-vms.md](epics/attached-vms.md) for the design questions.

### Faster networking for attached VMs on macOS

On macOS, an attached VM's frames reach the in-sandbox gvproxy by going
into podman machine through podman's gvproxy and krunkit, then through
OpenShell's supervisor, openshell-sandbox and the mbox relay. Outgoing
traffic comes back out the same way. That's 12 passes through a userspace
process and 3 gVisor stacks, against 8 and 1 on Linux. See
[attached-vm-packet-path.html](epics/attached-vm-packet-path.html) for the hop by
hop diagrams.

First, measure throughput once step 4 works, on macOS and on Linux
(hardware differences will make an exact comparison hard). Run iperf3 to a
server on the sandbox's loopback (`192.168.200.254` in the guest) to
measure the tunnel without the egress path.

Possible approaches if it's too slow:

- **vsock + unix socket (next research spike).** Wrap krunkit (via
  `helper_binaries_dir` in containers.conf) to add a `virtio-vsock` device to
  podman machine, if krunkit accepts more than one. A forwarder in podman
  machine bridges it to a unix socket on a volume mounted into the sandbox
  (podman driver config), where gvproxy listens. The tunnel would skip
  podman's gvproxy, the OpenShell relays and the mbox relay. Passing fds
  with SCM_RIGHTS instead of forwarding isn't worth it: fds can't cross
  the VM boundary, and AF_VSOCK is blocked in the sandbox.
- **`podman machine ssh` to a forwarder.** Same as above, but without
  changing podman. It still goes through podman's gvproxy (the ssh port is
  a gvproxy forward) and adds ssh crypto, but it skips the OpenShell relays,
  and it needs no daemon port in policy and no token.
- **Bigger MTU** on the in-sandbox gvproxy (passed to the guest by DHCP), so
  fewer frames pass through every hop.
- **Batching frames** in the daemon's netrelay and the in-sandbox relay.
- **gvproxy dials the daemon itself** (a patch adding a connect mode), which
  removes the in-sandbox relay. A small win, and the guest could then reach
  the daemon port.
- **Find out whether OpenShell's `control.sock` copies the data** or passes
  fds. If it copies, that's two copies to raise upstream.

Running our own VM instead of podman machine, or running attached VMs
nested inside podman machine, would also shorten the path, but either seems
excessive.

### Inspected (L7) VM egress

A sandbox's VM egress is all L4 (`tls: skip`) today: gvproxy's connections
pass through the sandbox's proxy untouched. That was needed for RHEL (the
CDN authenticates the guest's entitlement client certificate, and the guest
doesn't trust the proxy's CA), but for everything else what we want is
read-only (GET/HEAD) HTTP access, which needs inspection. L4 also runs into
OpenShell's policy validation:

- A host:port can't be in two rules with different TLS or protocol settings
  ("network endpoint ambiguity"). So VM egress can't include a host that the
  sandbox's own rules inspect: `tool:rust`'s crates.io rule had to become
  `tls: skip` too, and `github.com` (L7 in `github_ssh_over_https`, and in a
  repository's provider) can't be VM egress at all. The dev VM gets
  OpenShell's release RPMs by `gh release download` in the sandbox instead
  (`dev/vm-setup.sh`).
- An L4 endpoint for a host a provider has credentials for is refused unless
  it sets `allow_uninspected_credentials: true`.

Plan:

- VM egress becomes inspected and read-only (`protocol: rest`, `access:
  read-only`) by default; only `vm-egress:rhel` stays `tls: skip`.
- VMs trust their sandbox's proxy CA. The CA reportedly changes when a
  sandbox is stopped and started, so VMs need updating, not just setting up
  at creation:
  - the sandbox's entrypoint runs something like `mbox vm update-proxy-ca`,
    sending the current CA to the daemon, which stores it for the
    sandbox's VMs
  - the daemon passes it to each VM at start, as another SMBIOS credential
    (`mbox.proxy-ca`), and a VM whose CA changed while it was running is
    stopped (as it would be anyway, if the daemon noticed the sandbox
    stopping)
  - in the guest, a systemd unit (set up by cloud-init) installs the
    credential into `/etc/pki/ca-trust/source/anchors/` and runs
    `update-ca-trust` early in boot

Research first:

- Does stopping and starting a sandbox really give it a new proxy CA? Where
  is the CA in the sandbox?
- Do OpenShell's L7 rules work for gvproxy's connections like any other
  process's?
- How long can an SMBIOS type 11 string be, with krunkit, qemu and systemd
  (a PEM certificate is 1–2 KB; `io.systemd.credential.binary:` takes
  base64)?
- Does what the VM runs use the system CA bundle? dnf, podman and cargo do
  on Fedora; Python's `certifi` and anything with its own bundle don't.
- Do the read-only rules allow what VM workloads do: container registry
  token requests (GET) and HEAD requests for image layers, dnf's range
  requests, redirects to CDNs (each CDN host needs its own entry)?

### Proxy for RHEL packages

We care specifically about RHEL VMs, so they need to be able to install packages. We don't really want to just hand the sandbox an org ID and activation key.

- Goes against trying to shield credentials from the sandbox
- Potentially accumulate client registrations at a high tempo

We might also want to offer things like:

- Local caching of packages
- Ability to install from development repositories

### Non-RHEL VM images

RHEL and Fedora are supported. Support others (CentOS Stream, etc.) the same
way: the OS is detected from the image basename, perhaps with `--os` to
override it. Only RHEL gets subscription registration.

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

## Working with repo forks

THe workflow we are using now _only_ works when you have write access ot the destination repo,
because a fine-grained access is not capable of filing pull requests against a public repository.

One approach would be to try and use a classic PAT and confine it in the L7 policy to pushing to a particular fork,
and filing and comemnting on PRs.

Possibly a better approach would be to have the agent make up a PR bundle (`git format-patch` and a markdown PR body),
and have `mbox sandbox pr` for the user to run.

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
