The goal of this development sprint is to make multibox featureful enough to host its own development
(at least for some features - other features like working on MacOS virtualization are not possible.

## Scope of work

### A Fedora image type

Instead of trying to deal with mirrormanager, the mirror would be specified at global configuration and written into the image.

Fedora is used both for the dev VM and for the VMs the inner multibox creates.
It has current podman, matches the sandbox's userland, and needs no
registration (so no RHEL credentials end up in the dev VM).

Needed:

- `vmimage import` accepts Fedora Cloud image names
  (`Fedora-Cloud-Base-Generic-43-1.6.aarch64.qcow2`), recording `os = "fedora"`.
  `parse_basename` only knows `rhel-*` today. `--os` could override the guess
  (see "Non-RHEL VM images" in [future-work.md](../future-work.md)).
- cloud-init skips `rh_subscription` for Fedora and writes repo files pointing
  at the mirror (`vm.fedora_mirror`, or similar). Fedora 45 ships its repo
  files in `/usr/share/dnf5/repos.d/` (`/etc/yum.repos.d/` is empty), and a
  file of the same name in `/etc/yum.repos.d/` replaces one there (R5). So we
  write `/etc/yum.repos.d/fedora.repo` and `fedora-updates.repo` with
  `baseurl=`, and leave `fedora-cisco-openh264` and `updates-testing` alone
  (one disabled by default, the other pointing at a metalink we can't reach).
  The same files work in container builds.
- When a mirror is configured, sandbox image builds use it too (see "Mirrors
  in container builds"), and its host is VM egress in sandbox policy.
- The rest of what we do with cloud-init (`console=hvc0` with grubby, the
  first-boot marker on `hvc0`) works on Fedora unchanged (R5).

**Fedora release:** the sandbox stays at `fedora:latest`. The dev VM runs an
`mbox` binary built in the sandbox, which won't run on an older glibc, so the
dev VM has to be the same release. The agent checks that (the sandbox's
`/etc/os-release` against the image's description in `mbox vmimage list`) and
asks the user to import the matching Fedora image if there isn't one. The
multibox repository's agent docs say so.

### Options on VM creation

1. Allow specifying disk size when creating a VM
2. Allow specifying memory size when creating a VM, and allow changing it later (requires restart)
3. Allow specifying an additional image or images to bind as /dev/vd\* (see below)
4. Allow requesting nested virtualization
5. Allow specifying the CPU count (krunkit and qemu both use 2 today), changeable later like memory

Notes:

- Memory is the constant `MEMORY_MIB` (4096) today. It moves into `vm.json`, and
  the per-sandbox memory quota is checked against each VM's own value at start.
- Disk: `krunkit::create_disk` copies (APFS clones) the image, so the disk is
  the image's virtual size (about 10 GB for RHEL; Fedora Cloud is smaller).
  `--disk-size` grows it at create: `ftruncate` for raw (still sparse, still
  a clone), `qemu-img resize` for the qcow2 overlay. Growing the root
  filesystem is cloud-init's `growpart`/`resize_rootfs` (default in Fedora
  Cloud; Fedora uses btrfs, R5). No shrinking. Disk quotas count allocated
  blocks, so a large sparse disk doesn't count against quota until it's used.
- Nested virtualization is an option, not the default: it needs M3 or later
  and macOS 15 or later, it costs about 10% on CPU-bound work and 40–50% on
  fsync-heavy I/O, and it works only with krunkit (R1). krunkit ignores
  `--nested` silently on hardware without support, so multibox has to check
  itself. Without support, `--nested` fails with an explanation. It's
  recorded in `vm.json`.
- All of these go through the in-sandbox client too, so the protocol version
  goes up (and old sandboxes are told to be recreated).
- Changing memory/CPUs later: `mbox vm set <vm> --memory 8G`, taking effect at
  the next start (or with `--restart`).

**Quotas:** the per-sandbox defaults (8 GiB memory, 60 GiB disk, 3 VMs) are
tight for a dev VM with podman, an OpenShell gateway and nested VMs. A
repository's configuration can override them for its sandboxes. How that
works once a sandbox can have more than one repository is left until then.

### Image availability within a VM

1. (from above) Allow specifying an additional image or images to bind as /dev/vd\* (see below)
2. Add a vmimage to import a VM in place without copying _or_ moving.

Decided: `--attach-image <image>` (repeatable) on `vm create`. The obvious use is
attaching the same Fedora image the dev VM was created from, so the inner
multibox makes Fedora VMs. An alternative is attaching a very small image
instead (R7), if all we need is something that boots, runs cloud-init and
accepts ssh.

Notes:

- The guest sees a block device holding the bytes of the original qcow2 file,
  attached as `format=raw` by both backends. That was tried under krunkit (R2):
  the device starts with the qcow2 magic, and its sha256 is Fedora's published
  checksum, which is also the host store's key. It's about 600 MB rather than
  the 5–10 GB raw conversion, and the inner qemu backend can use it directly
  as a qcow2 backing file.
- qemu attaches it read-only (`readonly=on`), so one file can be attached to
  many VMs. krunkit has no read-only option (libkrun's `krun_add_disk2` takes
  a `read_only` flag, but krunkit always passes `false`), so for krunkit we use
  an APFS clone per attachment, in the VM's directory. Writes then land in
  the clone, never in the store. Adding a `readonly=` option to krunkit would
  be a small upstream patch.
- Attached images don't count against the disk quota.
- The image must be in the host's list; a sandbox can attach any image it
  could create a VM from.
- The VM record keeps the attachment, so later starts attach it again. If the
  image is deleted or updated on the host, a VM that has it attached must
  still start, or fail clearly. The image store only deletes unreferenced
  files at `vmimage prune`, so this means also counting attachments as
  references.

**Describing attached images to the guest:** at each start, the host passes
one SMBIOS type 11 string per attached image, giving its device, image name
and hash (the sha256 of the original qcow2, which the host's store already
keys by). For example (format to be settled):

```
io.systemd.credential:mbox.image.0=device=/dev/vdb name=fedora-43 sha256=...
```

Both backends can do this (R2): krunkit has `--oem-string` and qemu has
`-smbios type=11,value=...`. The guest sees the strings in
`/sys/firmware/dmi/entries/11-*` and with `dmidecode -t 11`. systemd turns
the `io.systemd.credential:` ones into system credentials
(`/run/credentials/@system/mbox.image.0`), so the guest side needs no parsing
of DMI tables.

That fixes stable naming. The cloud-init ISO is attached only at first boot,
so `/dev/vdX` names shift between the first and later boots, but the host
passes the right name at each start. How the host knows the device name
depends on the backend:

- krunkit: devices appear in command-line order (`vda`, `vdb`, `vdc`, as
  tried), so the host can compute `device=`. krunkit's virtio serials can't
  be set: libkrun 1.19 derives them from the file. libkrun's main branch uses
  the block ID krunkit passes, which is the file's basename, so a later
  libkrun would let the clone's file name set the serial.
- qemu: command-line order does *not* give device order. An explicit
  `-device virtio-blk-pci` came up as `vda`, ahead of earlier `-drive
  if=virtio` disks. qemu does set serials, though (`serial=mbox-image-0` gives
  `/dev/disk/by-id/virtio-mbox-image-0`), so for qemu the string should give
  the serial (`serial=mbox-image-0`) or the by-id path instead of a `vdX`
  name. Giving `/dev/disk/by-id/...` for qemu and `/dev/vdX` for krunkit keeps
  the guest side the same.

The hash is a convenience rather than a necessity: hashing the attached
Fedora qcow2 (570 MB) took 0.6 s in the guest.

In-place import (`mbox vmimage import-attached`):

- Registers the attached devices without copying them into the
  sha256-keyed store (`in_place` in the image's pointer file). `prune` and
  `delete` never touch the device.
- Takes everything from the SMBIOS strings: device, name, hash, and the
  original file name (which gives the OS, version and format). Only
  attached images can be imported in place; a general `--in-place` for any
  file wasn't needed.
- The credentials in `/run/credentials/@system` are readable only by root,
  so the setup script copies them somewhere readable and passes
  `--credentials <dir>`. (The device itself is `root:disk` 0660 too, so the
  setup script also has to give the `mbox` user access to it.)
- The qemu backend's overlay can use the attached block device directly as its
  backing file (`backing_fmt=qcow2`, since the device holds the qcow2 bytes).
  `qemu-img` isn't in the Fedora Cloud image, so the setup script installs it.

### Other repositories

Configuration is name => URL, openshell sandbox prefix, and features (see below)

There's an ability to attach a credential to a repository:

```
mbox repo set-credentials multibox
GitHub fine-grained access token: <waits for a paste>
```

This would probably be done by default from `mbox repo add`.

#### Q1. are credentials saved anywhere but a provider?

Probably the above just immediately creates a provider for the github-rw profile and sets the credentials there. Stashing the credential in a file or keyring seems unnecessary.

Needed beyond that:

- Replace the hardcoded `PROJECTS` (`src/project.rs`) and the provider name
  in `src/sandbox.rs` (`github-<repo>`, which can stay as the convention).
  linux-mcp-server becomes an ordinary configured repository. No migration
  and no built-in default: it's configured by hand like any other.
- Store repositories in `multibox.toml` (`[repos.<name>]`), editable with
  `mbox repo add|list|delete|set-features`. The configuration also holds VM
  quota overrides.
- The prefix plus task name has to fit OpenShell's 19-character limit
  (`MAX_NAME_LEN`), so `repo add` checks that the prefix leaves room.
- `entrypoint.sh` branches from `origin/HEAD` instead of `origin/main`.
- `mbox repo set-credentials` should say what the token needs: fine-grained,
  that one repository only, contents and pull requests read/write. The
  github-rw profile allows read-write to all of github.com and counts on the
  token being restricted.
- Also import the github-rw profile if it isn't imported yet (it's a manual
  step in the README today). That overlaps "Manage providers from within
  mbox" in future-work.md.
- Only GitHub, for now. The `github_ssh_over_https` policy entry and the
  github-rw profile both assume github.com.

### Features

I don't want to (at least yet) allow specifying arbitrary Containerfile or openshell policy content. Instead, when configuring an image, you would list a set of "features".

- They might abstract features that bundle content to install in the Containerfile with policy rules (`tool:uv`)
- They might only have one side or the other (`tool:make`, `vm-egress:crates.io`)

Initially implementation would be fixed in the rust code. Eventually, probably some way to specify custom features.

Features do not _only_ come from repository definitions:

- There are built in features that we always include by default (`tool:less`,
  `tool:tuicr`). `--no-default-features` leaves them out, for the minimal
  inner sandbox.
- Agent code is also a feature (`tool:codex`, `tool:claude`)

#### The Containerfile

Assemble one complete Containerfile from the features: the union of their
package lists in a single `dnf install`, then each feature's snippet (installers
like Claude's, files to copy). Write it out as a real file that can be looked
at, not only generated in memory. Layers aren't shared between images whose
package lists differ, but build caching still covers rebuilding the same image.
Start by generating today's Containerfile this way and see how it looks.

Rejected:

- one `RUN` per feature: many separate dnf invocations and layers
- a single install script run from one `RUN`: nothing cached, and less
  transparent

#### Inference egress

Not part of the feature system: egress to inference endpoints stays with the
OpenShell provider.

#### Policy

Policy is no longer baked into the image (`/etc/openshell/policy.yaml`): it's
generated from the features and global configuration (e.g. the mirror's host)
and passed with `openshell sandbox create --policy <file>`. So a policy
change, or a new mirror, doesn't rebuild images, and policy that depends on
configuration is no problem.

A running sandbox's policy can be replaced with `openshell policy set
--policy <file> --wait <sandbox>` (R3). Network policy changes are enforced
right away. Filesystem changes are accepted and reported as loaded, but only
take effect after `openshell sandbox stop`/`start`. So a change to a
repository's VM egress could be pushed to its existing sandboxes, though
it's not needed at first.

#### Image naming

Images are named `mbox-<repo>-<agent>` (and something like `mbox-none-<agent>`
for `--no-repo` sandboxes), so it's clear what each image in `podman images`
is for. Build caching takes care of some of the duplication between them.
Deleting a repository deletes its images.

### Stripped-down inner sandbox

The multibox running in the dev VM needs sandboxes to test with, but they
only need to exercise mbox itself, not do development:

```
mbox sandbox create --no-repo --no-default-features --bare <name>
```

- no `tool:claude`/`tool:codex`/`tool:tuicr`, so the inner image build needs
  none of their installers' egress
- the client stage builds as usual (the dev VM can reach crates.io)
- Fedora packages from the configured mirror

`--no-repo` has to be given explicitly: `mbox sandbox create <name>` without a
repository is an error, not a sandbox without one. Otherwise forgetting the
repository means deleting the sandbox and starting again. Multiple
repositories per sandbox may come later.

A `--no-repo` sandbox's features are the defaults (unless
`--no-default-features`) plus its agent's and any `--feature` options.

### Mirrors in container builds

The inner sandbox image is built from `registry.fedoraproject.org/fedora`, whose
dnf repos use metalinks and mirrormanager, like a VM's would. When a mirror
is configured, every sandbox image uses it, for least surprise: the generated
Containerfile rewrites `/etc/yum.repos.d` before the `dnf install`.

### Agent instructions

Every sandbox (that isn't bare) should get a AGENTS.md in the right place for the agent, that:

- Describes what's going on
- Describes the workflow (create a committed change, user will review locally, etc.)
- Tells how to use mbox vm

No initial support for customization globally or per-repository.
multibox will have an in-repo AGENTS.md that says "if developing multibox in a multibox sandbox, see docs/development/..."
(or inline if it's not too unwieldy)

Notes:

- Today the image writes a one-line pointer to `/etc/mbox/vms.md` into
  `~/.claude/CLAUDE.md` and `~/.codex/AGENTS.md`. That becomes the full
  generated file, which takes in what `vms.md` says.
- `vms.md` needs the new options (`--memory`, `--disk-size`, `--cpus`,
  `--nested`, `--attach-image`). Its network section has to describe whatever
  VM egress the sandbox's features give, rather than a fixed list. Generating
  that part from the features would keep it accurate.
- The multibox repository's own document covers the dev VM: picking the Fedora
  image that matches the sandbox's release, creating the VM (`--nested`,
  sizes, `--attach-image`), the setup script, the build → copy → test loop,
  and what can't be tested there (anything macOS). It should also tell the
  agent that `/usr/local/bin/mbox` is the sandbox's client, not the multibox
  being developed.

### The dev VM environment

Rebuilding the dev VM cheaply isn't a goal for now: sandboxes can be stopped
at any time, but not deleted, so the VM's disk persists. Snapshot/restore
(attached-vms.md step 4.4) would help later.

`dev/vm-setup.sh` is copied into the dev VM and run there as `mbox`. It can
be run again, and only changes what isn't set up yet. It:

- checks that `/dev/kvm` works (it's mode 0666 in Fedora, so no group change
  is needed), and fails clearly if the VM wasn't created with `--nested`
- installs qemu-kvm (`qemu-system-<arch>-core`, edk2), `qemu-img`,
  gvisor-tap-vsock, xorriso and rsync (podman is already in Fedora Cloud)
- installs OpenShell from the latest release's RPMs (`openshell` and
  `openshell-gateway`; from `OPENSHELL_RPMS`, downloaded in the sandbox,
  or else from GitHub), runs `loginctl enable-linger mbox`, enables `podman.socket` and the
  `openshell-gateway` user unit, and registers the gateway with `openshell
  gateway add --local https://127.0.0.1:17670`. (`openshell status`
  succeeds with no gateway configured, so it checks for "Connected".)
- generates an ssh key and adds `*.mbox.test` to `~/.ssh/config`, for the
  inner multibox's VMs
- gives `mbox` read access to the attached images' devices (`root:disk`
  0660 otherwise) with a udev rule written from the credentials
- with an mbox binary (`$MBOX`, `mbox` on PATH, or
  `~/multibox/target/debug/mbox`): links it into `~/.local/bin` (the ssh
  `ProxyCommand` uses `mbox` from PATH), sets `fedora.mirror` from the VM's
  own repo file, and imports the attached images in place from readable
  copies of the credentials
- leaves starting the inner daemon to the user (no systemd unit yet)

Tried on a host-level dev VM (`fedora-45`, `--nested --memory 8G --cpus 4
--disk-size 40G --attach-image fedora-45`): the whole setup takes about 30 s,
an OpenShell sandbox runs in the dev VM (`openshell sandbox create --from
registry.fedoraproject.org/fedora:latest`, 16 s including pulls), and mbox
built in the VM from Fedora's cargo (18 s) is configured and imports the
attached image. `mbox vm create` in the dev VM then stops at "qemu VMs are
only supported on macOS for now", which is what attached-vms.md step 5 is
about.

The agent's loop, from the sandbox: build `mbox`, copy the binary and the
sources (the inner sandbox image embeds and builds `client/`) in with rsync
over ssh (add `rsync` to the sandbox image), and run tests over ssh.

Anything the dev VM needs from the network comes through VM egress: the outer
sandbox's policy for gvproxy, which comes from the multibox repository's
features. Every VM in the sandbox gets that egress, which is fine here:

- the Fedora mirror
- `registry.fedoraproject.org` (inner sandbox base image)
- crates.io (`index.crates.io`, `static.crates.io`) for the inner client build
- OpenShell: the images the gateway pulls on first sandbox create. (Not its
  release RPMs: `github.com` can't be VM egress, since the sandbox's own
  rules for it are L7 and OpenShell refuses a host:port with different TLS
  handling in two rules. They're downloaded in the sandbox with `gh release
  download` and copied in; `OPENSHELL_RPMS` in `dev/vm-setup.sh`. See
  "Inspected (L7) VM egress" in future-work.md.) Since 0.1.10 the images
  are `quay.io/ai-openshell/supervisor` and `sandbox` (`quay.io`, with
  layers from `cdn01`–`cdn03.quay.io`); 0.1.4 used ghcr.io (R4).

The inner multibox's VMs reach the network through the inner sandbox's
gvproxy, then the inner OpenShell, then the dev VM's network and the outer
gvproxy. So anything they need has to be allowed at both levels. For Fedora
inner VMs, that's only the mirror.

Rust in the sandbox uses Fedora's packages (`cargo`, `rustc`, `clippy`,
`rustfmt`), not rustup: no `static.rust-lang.org` egress, and recent enough
for edition 2024. CI uses `stable`, so a very new language feature could
fail in the sandbox for a few weeks.

## Suggested order

1. ~~**Research spike: nested virtualization (R1).**~~ Done: it works with
   krunkit (see R1).
2. ~~**VM creation options**: memory, CPUs, disk size, `--nested`.~~ Done:
   `vm create --memory/--cpus/--disk-size/--nested` and `vm set
   --memory/--cpus [--restart]`, on the host and in sandboxes (protocol 4).
3. ~~**The Fedora image type and mirror config.**~~ Done: `vmimage import`
   recognizes Fedora Cloud images, and Fedora VMs use `fedora.mirror` when
   it's set. A host-level Fedora dev VM with nesting can now be created by
   hand. Still to come with features (step 5): the mirror's host as VM
   egress in sandbox policy, and the mirror in container builds.
4. ~~**`--attach-image`, the SMBIOS strings and in-place import.**~~ Done,
   as experimental options (`vm create --attach-image`, `vmimage
   import-attached`), kept in `src/vm/attach.rs` and a few hooks so they
   can be taken out again if multibox-in-multibox doesn't need them after
   all. Tried with krunkit and qemu on the host, and with an mbox built in
   a Fedora 45 dev VM. `dev/vm-setup.sh` sets up the dev VM; OpenShell and
   an L2 qemu-kvm guest run there (R1, R4), and the egress list above is
   what a host-level dev VM used.
5. ~~**Features**~~ Done: `src/feature.rs` has the catalog, and generates
   the Containerfile and the policy (passed with `--policy`); images are
   `mbox-<project>-<agent>`; `--feature`, `--no-default-features`, `mbox
   feature list`; the Fedora mirror is used in image builds and is VM
   egress. linux-mcp-server's image matches what we had (less codex, now
   that images are per agent); the unused `opencode` policy entry was
   dropped. A sandbox's Fedora VM installs packages through the mirror.
   `--no-repo` comes with repositories.
6. ~~**Repositories**~~ Done: `[repos.<name>]` in multibox.toml, `mbox repo
   add|list|set-features|set-credentials|delete`; tokens only in the
   `github-<repo>` provider (the github-rw profile is imported as needed);
   per-repository VM quota overrides (`repos.<name>.sandbox_vms.*`, found
   through the sandbox's registration); branches from `origin/HEAD`;
   `--no-repo` (the defaults plus `--feature`, which settles the open
   question below). linux-mcp-server and multibox are configured by hand.
7. ~~**Agent instructions**~~ Done: sandboxes with an agent get
   `~/.claude/CLAUDE.md` and `~/.codex/AGENTS.md`, generated from
   `containers/sandbox/instructions.md` (which replaces `vms.md`) with the
   sandbox's VM egress filled in; multibox has a root `AGENTS.md` (and a
   `CLAUDE.md` importing it) pointing at
   `docs/development/developing-in-a-sandbox.md`. Bare sandboxes no longer
   get the inference provider, and `--no-repo` ones don't need a git
   identity, so the inner sandbox works in the dev VM.
8. ~~**Dogfood**: create a multibox sandbox, have its agent create the dev VM and
   run the setup script, then start on Linux support (attached-vms.md step 5)
   from there.~~ Done (2026-11-30): a multibox sandbox's agent created and
   set up a Fedora 45 dev VM and delivered Linux support (attached-vms.md
   step 5) from there, testing host VMs and an inner sandbox's VMs in the
   dev VM. R6 is confirmed.

`--attach-image` and `vmimage import-attached` stay, still experimental:
the dev VM uses them. Revisit if they start to add costs elsewhere.

5 and 6 could swap, but features first means the repository configuration has
something to refer to from the start.

## Research

Done on an M3 Pro, macOS 26.7, krunkit 1.3.2 (libkrun 1.19, as shipped with
podman), qemu 11.1.3, OpenShell 0.1.4, using the RHEL 10.2 image,
Fedora-Cloud-Base-Generic-45-1.4.aarch64 and Alpine 3.24.4. The VMs were
started by hand with a NoCloud ISO whose `runcmd` wrote results to `hvc0`.

### R1 - nested virtualization on macOS

**Works with krunkit.**

- `krunkit --nested` (`-n`) calls `hv_vm_config_set_el2_enabled`. libkrun
  documents the requirement as M3 or later on macOS 15 or later. If the host
  can't do it, krunkit logs at debug level and carries on without, so
  multibox has to check support itself. The check is
  `hv_vm_config_get_el2_supported()` in Hypervisor.framework (libkrun loads
  it with `dlopen`), or check for `/dev/kvm` in the guest after boot.
- With krunkit's EFI firmware, RHEL 10.2 and Fedora 45 guests report "CPU: All
  CPU(s) started at EL2", KVM initializes its nested-virtualization trap
  handlers, and `/dev/kvm` exists (mode 0666 on Fedora). podman machine
  already runs its krunkit with `--nested`.
- An L2 kernel starts: inside the podman machine (Fedora CoreOS 44, same setup),
  `qemu-system-aarch64 -accel kvm -cpu host -M virt,gic-version=3` booted a
  Fedora kernel, which detected the KVM hypervisor and reached its expected
  panic for having no root filesystem in about 3 s of guest time. That
  never reaches device drivers, so it missed the problem below.
- **A full L2 boot needs `-M virt,gic-version=3,its=off`.** In the Fedora 45
  dev VM, booting Fedora 45 from an overlay on the attached image with
  qemu-kvm:
  - with qemu's default (GICv2) machine, the kernel stalls at 0.68 s (L1 has
    no GICv2 emulation: "disabling GICv2 emulation")
  - with `gic-version=3`, it gets into the initrd, then hangs as udev
    probes devices: a udev worker spins in `smp_call_function_many_cond`
    (soft lockups, RCU stalls), and with `-smp 1` it just stops. The
    likely cause is that MSIs, which go through the ITS, don't arrive. The
    IPI wait is probably secondary (IPIs don't use the ITS; the other CPU
    is presumably stuck waiting on a device), but that wasn't confirmed.
  - with `gic-version=3,its=off` (virtio-pci falls back to INTx), it boots:
    cloud-init done at 16 s guest uptime, 70 s wall-clock including
    firmware.

  So the qemu backend on Linux needs `gic-version=3,its=off` on aarch64, at
  least when nested (attached-vms.md step 5). Fedora's
  `/usr/share/edk2/aarch64/QEMU_EFI.fd` is a debug build that logs a lot to
  the serial console and is slow; `QEMU_EFI.silent.fd` is next to it.
- Cost: two runs each of RHEL 10.2, 2 vCPUs, 4 GiB, with and without
  `--nested`:

  | test                        | plain       | nested      |
  |-----------------------------|-------------|-------------|
  | sha256 of 2 GiB (CPU)       | 1.74–1.77 s | 1.95–2.01 s |
  | 3000 fork/exec              | 0.67–0.79 s | 0.80–1.01 s |
  | write 1 GiB + fsync         | 0.55–0.65 s | 0.88–0.89 s |
  | tar copy of `/usr/lib64`    | 0.86–1.10 s | 1.12–1.20 s |
  | 100 × `python3 -c pass`     | 0.74–0.87 s | 0.85–0.86 s |

  About 10–15% on CPU-bound work and 40–50% on fsync-heavy writes, with no
  difference in boot time. Enough to keep it opt-in.
- **qemu with hvf: not usable.** qemu 11.1.3 accepts
  `-machine virt,virtualization=on -accel hvf`, but with Homebrew's
  `edk2-aarch64-code.fd` the guest hung at 0% CPU with no console output. The
  same command without `virtualization=on` boots fine. Not pursued: `--nested`
  is krunkit-only on macOS. (On Linux hosts it's KVM's own nesting, a
  separate question for step 5.)

### R2 - extra disks and SMBIOS strings

- **SMBIOS type 11 works with both backends.** krunkit has `--oem-string`
  (repeatable) and libkrun's firmware provides SMBIOS 3.0 tables; qemu has
  `-smbios type=11,value=`. A 120-character string with a 64-character hash
  came through intact. systemd imports `io.systemd.credential:NAME=VALUE`
  strings as system credentials (`systemd-creds --system list`,
  `/run/credentials/@system/NAME`). Other strings are still readable from
  `/sys/firmware/dmi/entries/11-0/raw` or `dmidecode -t 11`.
- **Read-only:** qemu's `readonly=on` works (the guest sees `ro=1`, and writes
  fail). krunkit has no option for it: libkrun's API takes `read_only`, but
  krunkit hardcodes `false`, including on upstream main (October 2026).
- **Serials:** qemu's `serial=` works (`/sys/block/vdX/serial`,
  `/dev/disk/by-id/virtio-<serial>`). krunkit can't set them: libkrun 1.19
  generates IDs from the backing file (e.g. `16777234031651278`). libkrun main
  now uses the caller's block ID, which krunkit sets to the file's basename,
  truncated to 20 bytes.
- **Device order:** krunkit's devices are `vda`, `vdb`, ... in command-line
  order. qemu's are not: a `-device virtio-blk-pci` disk was `vda`, ahead of
  earlier `-drive if=virtio` disks.
- **qcow2 as a raw device:** attaching the Fedora qcow2 file with
  `format=raw` gives a 569 MB device starting with `QFI\xfb`. Its sha256 is
  Fedora's published checksum, and hashing it took 0.6 s in the guest.
  Using it as a qcow2 backing file in the guest is still to try, since it
  needs `qemu-img`, which isn't in the image.

### R3 - passing policy at sandbox create

- `openshell sandbox create --policy <file>` sets the sandbox's policy,
  overriding the built-in default and `OPENSHELL_SANDBOX_POLICY`.
  `openshell policy get --full <sandbox>` shows the effective policy.
- `openshell policy set --policy <file> --wait <sandbox>` replaces a live
  sandbox's policy, recorded as a new revision (`openshell policy list`).
  `openshell policy update` makes incremental changes (`--add-endpoint`,
  `--add-allow`, ...).
- Tried on a throwaway sandbox: changing an endpoint from example.com to
  example.org took effect right away (example.org reachable, example.com
  blocked). Adding `/var/tmp` to `read_write` was accepted and reported as
  "Loaded", but writes were still denied until a stop and start.

### R4 - OpenShell in a Fedora VM

- OpenShell's GitHub releases include Fedora RPMs (built for fc44, aarch64 and
  x86_64): `openshell` (CLI), `openshell-gateway` (with a systemd *user*
  unit) and `openshell-prover`. There are also tarballs and debs. The Mac
  uses the `nvidia/openshell` Homebrew tap, with the same release tarballs.
- The gateway RPM's quickstart covers it. It needs rootless podman with cgroup
  v2, subuid/subgid ranges (cloud-init's `mbox` user gets them on Fedora
  45), `systemctl --user enable --now podman.socket`, then
  `systemctl --user enable --now openshell-gateway`, which seeds
  `~/.config/openshell/gateway.toml` (podman compute driver) and generates the
  mTLS PKI. Then run `openshell gateway add --local https://127.0.0.1:17670`,
  and `loginctl enable-linger` so it survives logout.
- What it pulls: the supervisor image on first sandbox create.
  `quay.io/ai-openshell/supervisor:latest` is the documented default in
  0.1.10. 0.1.4 on the Mac pulls `ghcr.io/nvidia/openshell/supervisor:0.1.4`.
  `image_pull_policy = "never"` with a pre-pulled image is the air-gapped
  option, should that egress be a problem.
- Version: the dev VM installs the latest release, and the host is kept
  current (0.1.10 on the Mac now), so the inner multibox is tested against
  the same OpenShell as the outer one. The project has moved to
  `ai-openshell/openshell` on GitHub.
- The fc44 RPMs (0.1.4) install and work on Fedora 45: `dev/vm-setup.sh`
  installs them, and a sandbox runs in the dev VM.

### R5 - Fedora Cloud under krunkit and qemu

Fedora-Cloud-Base-Generic-45-1.4.aarch64 (596 MB qcow2, 5 GiB virtual), raw
conversion grown to 20 GiB, under krunkit with `--nested`, using multibox's
current user-data with `rh_subscription` omitted:

- Boots with krunkit's firmware. cloud-init (NoCloud on `vdb`) creates `mbox`
  with sudo, its ssh key and subuid/subgid. `growpart` and the btrfs resize
  work (20 GiB root). grubby is present. The first-boot marker reaches
  `hvc0`, and on later boots cloud-init reports
  `disabled-by-marker-file`. From start to the end of `runcmd` takes about
  15 s, including shutdown.
- podman, rsync, dnf5 and grubby are in the image. `qemu-img` isn't. SELinux
  is enforcing.
- Repo files are in `/usr/share/dnf5/repos.d/` (from `fedora-repos`), and
  `/etc/yum.repos.d/` is empty. A file of the same name in `/etc/yum.repos.d/`
  replaces one there: tried in `fedora:latest`, which is also 45, where
  `dnf5 repo info fedora` then shows the `baseurl` from `/etc`.
- Not tried under the qemu backend; that happens naturally as an L2 guest
  inside the dev VM.

### R6 - the shared guest subnet

**Confirmed in step 8:** an inner VM's `192.168.200.2` doesn't clash with
the dev VM's own (attached-vms.md step 5).

Not testable until the whole stack exists, but the risk looks low. An OpenShell
sandbox's workload namespace has only a loopback address and no routes
(`/proc/net/fib_trie`, `/proc/net/route`). So the inner gvproxy's
`192.168.200.0/24` exists only in its userspace stack and can't collide with
anything in the inner sandbox's kernel. The dev VM's own `192.168.200.2` is in
the dev VM's root namespace. Confirm when dogfooding: that an inner VM
reaches `192.168.200.254` (the inner sandbox) and the mirror.

### R7 - a minimal test image

- **Alpine** `alpine-3.24.4-aarch64-cloudinit-r0.qcow2` (192 MB, 516 MiB
  virtual; there are x86_64 builds too) boots under krunkit with multibox's
  user-data. Real cloud-init creates the user with its ssh key and sudoers
  entry, and grows the root filesystem. The `systemctl`/`grubby` lines fail
  harmlessly, and the marker still reaches `hvc0`. It's up in about 2.3 s.
  But there's no `bash` or `sudo` in the image, so the user's
  `shell: /bin/bash` breaks ssh login. It would need an image-type variant of
  the user-data (`/bin/sh`, and `doas` or installing `sudo`, which needs a
  mirror).
- **CirrOS** (about 20 MB) uses its own init, not cloud-init, so it doesn't
  understand `users:`/`runcmd`. Not tried.
- So it's a third of Fedora's size and boots much faster, but it's another OS
  type to support. Fedora is simpler to start with; revisit if L2 boot time
  or attach size turns out to matter.
