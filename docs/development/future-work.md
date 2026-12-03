Items marked **(v0.2)** are described in the user guide (`docs/src/`:
the introduction, getting started, and so on), which is written for v0.2.
The reference documentation (`docs/src/reference/`) describes the current
code.

## VMs

### No VM egress by default, and the Fedora mirror as a feature (v0.2)

Sandboxes get `vm-egress:rhel` by default, and their VMs may reach the
Fedora mirror whenever `fedora.mirror` is set. That's too loose: many
sandboxes don't need VMs at all, and allowing Fedora, RHEL, Ubuntu and so
on by default adds up. Instead:

- No `vm-egress:` feature is a default; repositories that need VM egress
  list it.
- Reaching the configured mirror is a feature, `vm-egress:fedora-mirror`
  (an error, or a warning, if `fedora.mirror` isn't set). Image builds
  can keep using the mirror regardless.

### Provisioning with full network access

Provisioning a VM (cloud-init: RHEL registration, the first package
installs) fails outright when the sandbox's policy doesn't allow what it
needs. Instead, provision a new VM with full network access, as a host VM,
before the sandbox can use it; then stop it and attach it to the sandbox,
with the sandbox's controlled network access. The failure mode then
becomes "can't install packages" rather than "provisioning fails".

### Changing VM egress without recreating the sandbox

Adding a `vm-egress:` feature to a repository (`mbox repo set-features`)
only takes effect for new sandboxes, since the policy is set when the
sandbox is created. As a special case, make changes to `vm-egress:`
features apply to existing sandboxes dynamically, by updating their
policies' `vm_egress` entry (`openshell policy set` or similar), so the
sandbox doesn't need to be recreated.

### Detect whether the ssh config is set up

`mbox vm create` always suggests `ssh <slug>.mbox.test`, which only works
with the `Host *.mbox.test` block from the documentation in `~/.ssh/config`. It
could check (e.g. with `ssh -G <slug>.mbox.test`) and print the
`mbox@<ip>` form, or setup instructions, when it isn't.

### Host keys for VMs

`mbox vm ssh-proxy` hosts currently skip host key checking. If that turns
out to matter, mbox could record each VM's host key (e.g. from cloud-init's
output) and write a known_hosts file keyed by `<slug>.mbox.test`.

### Snapshot and restore

Let an agent snapshot a VM and restore it later, so a test fixture (or the
multibox dev VM) can be reset cheaply instead of recreated. This was step
4.4 of [attached-vms.md](epics/attached-vms.md), deferred. APFS clones (raw
disks under krunkit) and qcow2 overlays (qemu) both make this cheap; the
disk quota has to count snapshots.

### Linux VM loose ends

qemu-kvm VMs work on aarch64 Linux (attached-vms.md step 5). Left over:

- x86_64 is untested. `-bios OVMF_CODE.fd` probably doesn't boot on Fedora
  (the split OVMF build wants pflash); it may need `-drive if=pflash` with
  a copy of `OVMF_VARS.fd`.
- `--nested` is krunkit-only. On Linux it would be KVM's nesting (`-M
  virt,virtualization=on` on aarch64, given a host with
  `kvm-arm.mode=nested`; on x86 just `-cpu host`).
- Whether `its=off` is needed on a Linux host that isn't itself nested.
- multibox leaves the host 4G, so an 8G host (or dev VM) can't run a VM
  with the default 4G. The reserve, or the default, could scale with the
  host's memory.

### Daemon autostart

The daemon is started on demand by `mbox vm` commands, or by hand. A
LaunchAgent on macOS and a systemd user unit on Linux would start it at
login, so a sandbox can create VMs without the user having started it
first (today a sandbox's client just reports that the daemon isn't
running). On Linux, VMs are the daemon's children and so in its cgroup,
so the unit needs `KillMode` thought through.

### Faster networking for attached VMs on macOS

On macOS, an attached VM's frames reach the in-sandbox gvproxy by going
into podman machine through podman's gvproxy and krunkit, then through
OpenShell's supervisor, openshell-sandbox and the mbox relay. Outgoing
traffic comes back out the same way. That's 12 passes through a userspace
process and 3 gVisor stacks, against 8 and 1 on Linux. See
[attached-vm-packet-path.html](epics/attached-vm-packet-path.html) for the hop by
hop diagrams.

First, measure throughput, on macOS and on Linux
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

A possible intermediate step: today the org ID and activation key go in the
cloud-init user-data (`rh_subscription`), and cloud-init keeps copies under
`/var/lib/cloud` (`user-data.txt*`, `cloud-config.txt`, `obj.pkl`). The ISO
is only attached at first boot, so only those copies remain. Either:

- `runcmd` installs a one-shot unit that removes them at the next boot
  (removing them from `runcmd` itself may not work: `obj.pkl` is rewritten
  at the end of the stage), or
- keep them out of user-data: pass them as SMBIOS credentials at the first
  start only (as `--attach-image` passes `mbox.image.*`), and `runcmd`
  registers with `subscription-manager` from `/run/credentials/@system/`,
  which doesn't survive a reboot.

Only the entitlement client certificates would then remain in the VM.

We might also want to offer things like:

- Local caching of packages
- Ability to install from development repositories

### Non-RHEL VM images

RHEL and Fedora are supported. Support others (CentOS Stream, etc.) the same
way: the OS is detected from the image basename, perhaps with `--os` to
override it (`mbox vmimage import --os=rhel ...`). Only RHEL gets
subscription registration.

A very small image (Alpine's cloud-init image boots in about 2 s) would be
a cheaper fixture where all a test needs is something that boots and
accepts ssh, but it needs its own variant of the user-data (no `bash` or
`sudo`). See R7 in [multibox-in-multibox.md](epics/multibox-in-multibox.md).

### Importing VM images from a URL

`mbox vmimage import [-d <description>] <image-name> <url>` downloads the
image with progress, hashing it as it goes, and records the URL.
`mbox vmimage update <image-name>` with no URL then re-downloads from the
recorded URL. That is useful for operating systems with stable download
URLs, but not for RHEL, whose portal links expire.

## Boxes

### `mbox connect` (v0.2)

`mbox connect [--agent/--shell] <slug>` opens an interactive session in any
kind of box, by whatever means works: the agent or a shell for a sandbox,
ssh for a VM. For a sandbox's VM, which the host has no network path to,
that would mean going through the sandbox (`openshell sandbox exec`, or
the daemon asking the sandbox's client for a reverse stream).

Getting started uses `mbox connect --shell <sandbox>` to open a shell for
reviewing changes with `tuicr`.

## Shell completion

`mbox completions <shell>` for bash/zsh, including dynamic completion of
box names (sandboxes, VMs) and image names, e.g. via clap_complete's
dynamic completion support.

## Random box names

An explicit flag, perhaps `--random-name`/`--rn`, to generate a slug such as
`bold-whisk` (mcpvm used adjective-utensil names) instead of requiring one.

## Releases and installation (v0.2)

Installation describes `curl -LsSf https://multibox.sh/install.sh | sh`,
which downloads the latest release from GitHub and installs it in the
user's home directory. Neither exists yet: build release binaries (macOS
aarch64, Linux x86_64 and aarch64) in a GitHub Actions workflow on tags,
and publish `install.sh` with the website (`web/`).

## Toolboxes

Basic use case for a Toolbox is Fedora or RHEL development. The user is running on a Mac (though this could also replace Toolbx usage on Linux) and wants to perform a development task that requires native tooling.

```
mbox toolbox create [registry/image] <slug>
```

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

## Repositories

### Self-describing repositories and custom features

Repositories are configured with `mbox repo add`, and their sandbox images
and policy come from a fixed catalog of features (`src/feature.rs`). Do we
provide a way for a repository to self-describe: list its features, define
custom ones, or provide a Containerfile? Users might also want features of
their own in `multibox.toml`.

### More than one repository per sandbox

Sandboxes have exactly one repository, or none (`--no-repo`). Several would
raise how features and per-repository VM quotas combine.

### Hosts other than GitHub

Only GitHub repositories are supported: `repo add` checks the URL, and the
`github_ssh_over_https` policy entry and the github-rw provider profile
both assume github.com. GitLab (including self-hosted instances) is the
obvious next one.

### Pull requests through the host (v0.2)

**Problem.** A sandbox's repository token is a fine-grained PAT with
Contents and Pull requests read/write, and the github-rw profile lets the
sandbox use it for anything on github.com. Contents write is enough to
*merge* pull requests, push to the default branch and publish releases with
arbitrary content, so a misbehaving agent can do much more than propose a
change. And the workflow only works with write access to the repository
itself: a fine-grained token can't file a pull request from a fork against
a public repository.

**Proposal.** Sandboxes don't get write credentials at all. The agent asks
the host to file the pull request, over the daemon protocol, and the host
pushes and files it with credentials that never enter the sandbox.

In the sandbox:

```
mbox pr create --title <subject> --body-file <file> [--draft]
```

The client makes a bundle of the task branch against what it was based on
(`git bundle create - <base>..HEAD`, e.g. `origin/HEAD..HEAD`) and sends
a `pr-create` request: the title, the body, the base branch, and the bundle
base64-encoded. Running it again updates the same pull request. The
sandbox can't choose the repository: the daemon finds it from the sandbox's
registration, as it already does for VM quota overrides.

On the host, the daemon:

1. Keeps a bare clone of each repository under
   `$XDG_CACHE_HOME/multibox/repos/<repo>.git`, and fetches the base branch
   so the bundle's prerequisites are there.
2. Checks the bundle: a size limit, `git bundle verify`, exactly one ref,
   and that its tip descends from the base branch. It fetches it with
   `transfer.fsckObjects` into a private ref namespace. Nothing is checked
   out and nothing from the repository is run (a bundle carries no hooks
   or config).
3. Pushes it to a branch whose name the host chooses (e.g. `mbox/<task>`),
   force-pushing on later updates, to the repository's configured push
   remote: a fork (`repos.<name>.fork`, set with `mbox repo add --fork`),
   or else the repository itself.
4. Files the pull request (`owner:branch` from a fork), or finds the one
   already open for that branch, and returns its URL.

Host credentials: the simplest is the user's own `gh` login (`gh auth
token`), which can file pull requests from forks, unlike a fine-grained
PAT. It's broad, but it never leaves the host and the daemon only uses it
for these steps. A dedicated token per repository is the alternative.

Sandbox credentials become optional and read-only: none for a public
repository (clone and fetch are anonymous), and a Contents read-only token
for a private one, under a read-only profile (git smart HTTP reads and API
GETs only). `gh` keeps working for reading issues and pull requests.

Open questions:

- Should filing need the user's approval? Filing a pull request is
  public. Options: always file (the user reviews the pull request on GitHub
  anyway), or queue the request until the user runs something like `mbox pr
  approve <sandbox>` (or answers a notification), perhaps per repository.
  Queueing also covers the earlier idea of the user filing the agent's
  prepared change by hand.
- Can the agent comment on, or read review comments on, the pull request
  without a token? For public repositories, reads are anonymous (with low
  rate limits). Replying to reviews could be another daemon request.
- Should the host check the commits (author identity, no changes under
  `.github/workflows/` without a flag) before pushing? A fork's pull
  request against a public repository doesn't get the repository's secrets
  in CI, but one pushed to the repository itself does.
- The client needs `git` (it's in every image), and the protocol version
  goes up.
- The agent instructions say "commit, the user reviews locally"; they'd
  describe `mbox pr create` instead of `gh pr create`.

Getting started describes the user's side: `mbox repo add` checks whether
the user has a fork of the repository, and if not, offers to create one
(saying no means filing pull requests fails until they create one), and
the pull request is filed with `gh` outside the sandbox.

## Agents and inference providers (v0.2)

Repositories' GitHub providers are managed by mbox (`mbox repo add` and
`set-credentials` create the `github-<repo>` provider, importing the
github-rw profile if needed). Inference isn't: the enmaas profile and
provider are set up by hand (the instructions were removed from the
README, and aren't in the documentation), and EnMaas is the only
inference endpoint supported. Every sandbox with an agent gets the
`enmaas` provider.

Getting started describes agents and providers as named objects:

```
mbox agent create --claude-code claude
mbox agent create --codex codex
# Uses ANTHROPIC_API_KEY from the environment
mbox provider create --anthropic-api-key anthropic --from-existing
mbox agent create --claude-code --provider anthropic
mbox sandbox create -a claude -r multibox-sample first-recipe
```

- An agent without a provider uses the agent's own login (a Claude or
  ChatGPT subscription), done in each sandbox.
- Provider types: `--anthropic-api-key`, and `--redhat-enmaas` for the
  current EnMaas setup.
- `sandbox create` takes the agent (`-a <agent>`) and repository
  (`-r <repo>`) as options and the task as the argument, instead of
  `--claude`/`--codex` and `<repo>/<task>`.

- Import provider profiles, and update them when mbox's copies change
  (the enmaas profile gained a second credential for Claude, which existing
  providers had to be updated for by hand)
- Create the inference provider and set its credentials
- Non-EnMaas inference credentials (other endpoints, the agents' own
  subscriptions)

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

### tmux

`mbox select` only supports kitty (`--kitty`, required). A `--tmux` mode
would open sandboxes in tmux windows instead.

### Global hotkey for GNOME

We can't do an above-everything popup (without a shell extension) but that doesn't
really matter very much since we're switching to Kitty anyways.

## Standing instructions

Every sandbox with an agent gets generated instructions
(`containers/sandbox/instructions.md`: the workflow, the network, VMs), but
they can't be customized. Have a way to add global and per-repository
instructions to agent context in every sandbox.

## Backups and archiving

Podman and OpenShell can be fragile and leave a sandbox in a broken state, possibly losing work. Do regular backups of agent sessions and repository state.

After completing a task, we might want to go back and look and the session or possibly resume it, even after the sandbox and underlying container have been deleted.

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
