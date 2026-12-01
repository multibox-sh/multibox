# VM port

Plan for bringing the functionality of
[mcp-vm-scripts](https://github.com/owtaylor/mcp-vm-scripts) (`mcpvm`) into
`mbox`. It keeps parity for the core lifecycle but follows the CLI shape in
`cli-map.md` (since merged into [future-work.md](../future-work.md)).

## Status

All steps are done and the vfkit path has been tested end to end on macOS:
import (with raw conversion), create, ssh, stop/start, image delete while
a VM still uses the data, VM delete with prune. RHEL registration was only
tested with placeholder credentials. The libvirt backend has not been run
yet.

`mbox vm ssh-proxy` was added afterwards (see below). It has been tested
against a running VM; starting a stopped VM on connect has not been tested.

## What mcpvm does today

- `setup --version=X.Y [--playbook=P] [NAME]` checks prerequisites, then:
  - loads `~/.config/mcpvm/config.env` (REDHAT_ORG_ID / REDHAT_ACTIVATION_KEY)
  - picks `~/.ssh/id_ed25519.pub`, falling back to `id_rsa.pub`
  - finds `~/.local/share/mcpvm/rhel-X.Y-<arch>…` (on macOS it converts the
    qcow2 to raw once)
  - builds a cloud-init ISO (hostname, rh_subscription, user with
    NOPASSWD sudo and the ssh key, avahi, then disables cloud-init)
  - creates and starts the VM, waits for an IP, and keyscans the VM into
    `~/.ssh/known_hosts` as `<name>.local`
  - runs the playbook, if one was given, after mDNS resolves
- `list`, `start`, `stop`, `delete`. Names must start with `mcpvm-`, and
  random adjective-utensil names are generated.
- macOS backend (vfkit):
  - APFS clone (`cp -c`) of the raw base image
  - EFI vars, a random `52:54:00:…` MAC, and NAT networking
  - vfkit runs in the background with a pid file, a `.state` file and a
    serial log
  - the IP comes from `/var/db/dhcpd_leases`, matched by MAC
  - stop sends SIGTERM, then SIGKILL after 15s
- Linux backend (libvirt):
  - `virsh -c qemu:///system`
  - a qcow2 overlay on the base image (16G)
  - os-variant from `osinfo-query`, then `virt-install --import`
  - the IP comes from `domifaddr --source lease`
  - stop is `shutdown`; delete is `destroy` plus `undefine --remove-all-storage`

## Decisions

- **Drop all mDNS**: no avahi package or runcmd, no `fqdn: <name>.local`,
  and no waiting on hostname resolution.
- **Connect by IP**, at first. `mbox list` shows the address of running
  VMs, and `vm create` printed `ssh <user>@<ip>`. Since `vm ssh-proxy` was
  added, VMs have a fixed `mbox` user and `vm create` prints
  `ssh <slug>.mbox.test`.
- **No host key handling**:
  - no keyscan, and `~/.ssh/known_hosts` is never touched
  - the suggested ssh config turns off host key checking for the hosts
    the ssh proxy serves; if host keys are wanted later, they'll be keyed
    by hostname
- **`vm ssh-proxy`, added later**:
  - `mbox vm ssh-proxy <name>.mbox.test [port]` is an ssh ProxyCommand
  - it starts the VM if it is stopped
  - it waits up to 120s for an address and for the port to accept
    connections, then relays stdin/stdout over TCP
  - it's done in-process, with no daemon
- **No daemon.** VMs are still launched directly by the command, and vfkit
  keeps its pid file.
- **Config vs. state**:
  - `multibox.toml` holds everything that is config: `rhel.*`, and each
    image's description and OS
  - which file an image currently points to is state, so it goes in
    `images/<name>.json`
  - each VM is entirely state, in `vms/<slug>/vm.json`
- **RHEL only, local files only**:
  - images are imported from files you've downloaded
  - other operating systems and download-by-URL are future work
- **Images are named**, replacing `--version`. The file lives in
  `images/<sha256>/<basename>`.
- **`vmimage update <name> <file>`**: the file is required.
- **Prune**: one routine removes `images/<name>.json` files with no config
  entry, and `images/<sha256>/` directories referenced by neither an image
  `.json` nor a `vm.json`. A VM keeps its image data until the VM is deleted,
  even if the image itself goes away. Prune runs at the end of every `vm`
  and `vmimage` command that changes something.
- **XDG paths on both platforms** (`$XDG_CONFIG_HOME` / `$XDG_DATA_HOME`,
  defaulting to `~/.config` / `~/.local/share`), not
  `~/Library/Application Support`.
- **Start fresh**: nothing migrates. The user sets the config with
  `mbox config set`, imports existing qcow2s with `vmimage import --take`,
  and deletes the old `mcpvm-*` VMs with the old scripts.
- **Not carried over** (completion and random names are noted in
  future-work):
  - `--playbook`
  - random names (the slug is required)
  - the completion scripts
  - `list --name-only`
  - the `mcpvm-` prefix

## CLI

```
mbox list                                    # sandboxes + VMs

mbox config get|unset <key>
mbox config set <key> <value>

mbox vmimage import [-d <desc>] [--take] <name> <file>
mbox vmimage update [--take] <name> <file>
mbox vmimage list                            # addition
mbox vmimage delete <name>                   # addition

mbox vm create -i <image> <slug>
mbox vm start|stop|delete <slug>
```

## Data

`~/.config/multibox/multibox.toml`:

```toml
[rhel]
org_id = "1234567"
activation_key = "me-mbox"

[vmimage."rhel-10.2"]
description = "RHEL 10.2"
os = "rhel"                    # only rhel for now
```

- The file is read and written with `toml_edit`, so hand edits and
  comments survive.
- `config get/set/unset` take TOML dotted keys, so image names containing
  dots need quotes, e.g. `vmimage."rhel-10.2".description`.
- `set` writes strings, and only to leaf keys.
- Removing a `[vmimage.…]` entry by hand counts as deleting the image: the
  next prune removes its `.json` and any data no VM uses.

`~/.local/share/multibox/`:

```
images/<name>.json                 # current pointer: sha256, file basename, version, arch, imported
images/<sha256>/<basename>         # the imported qcow2
images/<sha256>/<stem>.raw         # macOS only: converted once on first use
vms/<slug>/vm.json                 # slug, image name + sha256, mac, created
vms/<slug>/cloudinit.iso
vms/<slug>/disk.raw | disk.qcow2
vms/<slug>/efi-vars, vfkit.pid, vfkit.log, serial.log   # vfkit only
```

- Image names follow `[a-z0-9][a-z0-9.-]*`. A VM exists when
  `vms/<slug>/vm.json` exists.
- JSON files are written to a temp file and then renamed into place.
- `vm.json` records the image's sha256, so it still points at the right
  file after the image is updated.
- The libvirt domain is named `mbox-<slug>`, and the guest hostname is
  `<slug>`.
- Slugs use the same rules as sandbox task slugs (lowercase, digits, `-`),
  up to 63 characters.

## Behaviour details

- **Image metadata from the basename**:
  - the file must match `rhel-<X.Y>-<arch>…` (the Red Hat KVM guest image
    naming), otherwise import fails with an explanation
  - the version feeds the libvirt os-variant
  - the arch is `x86_64` or `aarch64`; a mismatch with the host is an error
    at import time
- **Import / update**:
  - `import` adds the config entry and `<name>.json`. It fails if the
    config entry already exists and points to `update` instead.
  - `update` needs an existing config entry. If `<name>.json` is missing,
    `vmimage list` shows the image as "not imported" and `update` fills it in.
  - hash the file, then copy it into a temp file under `images/` and rename
    it into place
  - `--take` renames the original instead, falling back to copy and delete
    across filesystems
  - `update` with an unchanged hash reports "up to date". Otherwise it
    rewrites `<name>.json`, and prune handles the old directory.
- **`vmimage delete`**: removes the config entry, then prunes.
- **`vmimage list`**: driven by the config entries. It shows name,
  description, the current file (or "not imported") and how many VMs use
  each image.
- **Cloud-init**:
  - user-data is built as a `serde_json::Value` and emitted after
    `#cloud-config` (JSON is valid YAML). This replaces the sed
    substitution, so values are properly escaped.
  - It sets the hostname, rh_subscription (requires the `rhel.*` config)
    and a fixed `mbox` user with sudo and the ssh key, then disables cloud-init.
  - The ISO is still made with `hdiutil makehybrid` on macOS and `xorriso`
    on Linux.
- **`vm create`**:
  - validates the slug, image, config and ssh key, then checks backend
    prerequisites
  - makes the VM directory, the ISO and `vm.json`, then creates and starts
    the VM
  - waits up to 60s for an IP, then prints `ssh <slug>.mbox.test`
  - if it fails after the directory exists, it tells the user to run
    `mbox vm delete <slug>`
- **vfkit**:
  - the same command line as today
  - spawned with `process_group(0)` so a Ctrl-C in the terminal doesn't
    reach it; stdin is null and the output is appended to `vfkit.log`
  - "running" means `kill(pid, 0)` succeeds and `ps -o comm=` shows vfkit,
    which guards against pid reuse after a reboot
- **libvirt**:
  - the same commands as today; `osinfo-query` picks `rhel<X.Y>`, then
    `rhel<X>-unknown`, then `rhel-unknown`
  - the disks move from `~/.local/share/libvirt/images` to `vms/<slug>/`,
    which has the same qemu:///system permission situation as the old
    base-image directory
  - delete runs `destroy` (if running) and `undefine --nvram`, then removes
    the VM directory itself instead of using `--remove-all-storage`
  - not tested yet; the user will try it on Linux later
- **`mbox list`**:
  - output looks like:

    ```
    TYPE     NAME          STATE     ADDRESS
    sandbox  mcp-fix-bug   Ready
    vm       rhel-test     running   192.168.64.5
    ```

  - If openshell is missing or fails, it warns and lists VMs only.
  - The IP lookup is a single read of the lease file or `domifaddr`, with no
    waiting.

## Layout

```
src/paths.rs           # XDG config/data dirs, atomic JSON write helper
src/config.rs          # multibox.toml (toml_edit), key paths, `mbox config`
src/vmimage.rs         # image config + pointer, basename parsing, import/update/delete, prune
src/vm/mod.rs          # VmRecord, slug rules, create/start/stop/delete flow, Backend trait
src/vm/cloudinit.rs    # user-data/meta-data generation, ISO creation
src/vm/vfkit.rs        # macOS backend, pid handling
src/vm/dhcp.rs         # /var/db/dhcpd_leases parser
src/vm/libvirt.rs      # Linux backend, domifaddr / osinfo parsing
src/list.rs            # `mbox list`
```

- Both backends compile on both platforms, so clippy and tests cover them
  everywhere.
- The backend is selected with `cfg!(target_os)`.

## Crates (new)

toml_edit, rustix (kill/signals), getrandom (MAC).

## Steps

1. `paths`, `config`, and `mbox config get/set/unset`, with tests for
   key-path parsing and comment-preserving edits.
2. `vmimage`: basename parsing, import/update (`--take`), list, delete and
   prune, with tests (prune against a temp data dir).
3. VM core: `VmRecord`, slug rules, cloud-init generation (tests), ISO
   creation, ssh public key lookup.
4. vfkit backend and the lease parser (tests), then `vm
   create/start/stop/delete`. Test manually on macOS against a real RHEL
   image.
5. libvirt backend and its parsers (tests). The user tests it on Linux
   later.
6. `mbox list`.
7. Docs:
   - README sections
   - cli-map: update the vmimage lines
   - future-work: drop "pull in mcp-vm-scripts" and the mDNS references;
     add the deferred items
