# Architecture

A high-level map of multibox: what the pieces are, where they keep their
state, and how they run concurrently. It's for orienting yourself before
changing the code, and for judging what a larger change touches. The
details are in the module documentation (`//!` comments) of the files
named here, and the user-visible behavior is in the reference chapters
(`docs/src/reference/`).

Epic plans (`docs/development/epics/`) have an "Architectural changes"
section saying how they would change this document; when such a change
lands, update this document with it.

## Major components

```text
host
  mbox CLI ──────────► openshell, podman, kitten
     │ unix socket          │
     ▼                      ▼
  mbox daemon          OpenShell gateway
     │                      │ runs
     │                      ▼
     │                 sandbox (container)
     │ ◄── TCP+token ── agent / shell, mbox client,
     │ ◄── VM frames ── network agent ── gvproxy ──► network (sandbox policy)
     │
     ├── krunkit / qemu (one per VM, host and sandbox VMs alike)
     └── gvproxy (one per host VM) ──► network
```

### The `mbox` CLI (`src/`)

One binary does everything on the host. Most commands run in the user's
process and talk to external programs (always through `src/exec.rs`):

- **Configuration** (`config.rs`): `multibox.toml`, edited with
  `toml_edit` so the user's comments survive. Repositories (`repo.rs`),
  agents (`agent.rs`) and inference providers (`provider.rs`) are tables in
  it. Secrets (GitHub tokens, API keys) are never stored by multibox: they
  go into OpenShell providers, which inject them into requests as they
  leave a sandbox.
- **Sandbox creation** (`project.rs`, `sandbox/mod.rs`, `feature.rs`,
  `image.rs`): a sandbox's repository, agent and options are resolved into
  a list of features; the features generate a Containerfile and an
  OpenShell network policy. The CLI checks the local daemon, builds the
  image with podman if its context changed, and passes a fresh token to
  `openshell sandbox create --detach --tty -o json`. It registers the
  returned OpenShell ID and the token hash over the daemon's Unix socket,
  then attaches if requested. The image's entrypoint
  (`containers/sandbox/entrypoint.sh`) clones the repository and runs the
  agent in a loop.
- **Interactive use** (`connect.rs`, `tui/`, `kitty.rs`, `list.rs`):
  `mbox connect` attaches to a sandbox's main process or a shell in a
  sandbox or VM; `mbox select` is a full-screen picker and create form;
  kitty remote control arranges a window per sandbox.
- **VM images** (`vmimage.rs`): imported into a content-addressed store,
  converted to raw on first use where the backend needs it.
- **Daemon client** (`daemon/client.rs`): `mbox vm` commands are requests
  to the daemon, which is started in the background if it isn't running.

The CLI doesn't run VMs itself, and is the only part that touches
OpenShell providers, podman and kitty.

### The daemon (`src/daemon/`, `src/sandbox/`, `src/vm/`)

`mbox daemon run`: one per user, the parent process of every VM.

- **Protocol** (`daemon/protocol.rs`, shared with the in-sandbox client):
  one JSON request per connection; progress messages and keepalives; a
  final reply; after which some requests turn the connection into a raw
  stream (to a VM port, or a VM's network link). `PROTOCOL_VERSION` makes
  mismatched clients fail clearly.
- **Access** (`daemon/mod.rs`, `sandbox/table.rs`): a unix socket in a
  0700 directory for the host (`Scope::Host`, all VMs), and a TCP port for
  sandboxes, which must send their token first (`Scope::Sandbox`, only
  their own VMs, with quotas). Everything from a sandbox is untrusted.
  The daemon loads registrations into a table keyed by OpenShell ID at
  startup. Authentication and repository quota lookups use that table.
- **VM manager** (`vm/manager.rs`): create, start, stop, restart, set,
  delete and enforce quotas.
- **Sandbox lifecycle** runs in `sandbox/lifecycle.rs`. Each OpenShell poll
  checks running VMs for owners outside Ready. When an owner disappears,
  the table retires it and the manager sweeps its VMs by owner ID. The
  cleanup rules for resource types are in the
  [sandbox table module docs](../../src/sandbox/table.rs).
- **Hypervisor backends** (`vm/machine.rs`, `vm/krunkit.rs`, `vm/qemu.rs`):
  krunkit (macOS default) and qemu (Linux, experimental on macOS). Every
  VM has the same shape: a hypervisor process whose virtio-net is one end
  of a socketpair, a serial console logged to a file, and a
  backend-specific way to ask the guest to shut down. VMs are configured
  on first boot by cloud-init (`vm/cloudinit.rs`).
- **Networking** (`vm/netrelay.rs`, `vm/gvproxy.rs`): the daemon relays
  the VM's network frames to a gvproxy (a userspace NAT network). For a
  host VM, gvproxy runs on the host as the daemon's child. For a
  sandbox's VM, gvproxy runs *in the sandbox*, so the VM's traffic is
  subject to the sandbox's OpenShell policy; the frames cross between them
  over a TCP connection to the daemon.
- **ssh** (`vm/ssh_proxy.rs`): `ssh <vm>.mbox.test` reaches a VM through
  an ssh `ProxyCommand`, which asks the daemon (on the host) or the local
  gvproxy (in a sandbox) for a connection, starting the VM if needed.

### The in-sandbox client (`client/`)

A separate, small crate, built inside each sandbox image from sources
embedded in the host `mbox`. It provides `mbox vm` and `mbox vmimage
list` in the sandbox by talking to the daemon over TCP with the sandbox's
token, and runs the sandbox's **network agent** (`client/src/net.rs`): a
background process that watches the daemon for the sandbox's running VMs
and, for each, starts a gvproxy and relays frames between it and the
daemon.

### External programs

multibox builds on, rather than reimplements: OpenShell (sandboxes,
network policy, credential injection), podman (image builds, and on macOS
the podman machine that runs OpenShell's containers), krunkit or qemu
(VMs), gvproxy (VM networking), and kitty (terminal integration). Their
CLIs and file formats are interfaces multibox depends on.

## Filesystem layout

multibox uses XDG locations on every platform, macOS included.

### Configuration: `$XDG_CONFIG_HOME/multibox/` (`~/.config/multibox/`)

- `multibox.toml`: everything the user configures: repositories, agents,
  providers (without their secrets), VM image descriptions, limits and
  settings. Written by the CLI only, atomically (write and rename).

### Data: `$XDG_DATA_HOME/multibox/` (`~/.local/share/multibox/`)

State that multibox maintains, which the user doesn't edit:

| Path | Owner | Contents |
| ---- | ----- | -------- |
| `images/<name>.json` | CLI | Which stored file an image name points to |
| `images/<sha256>/` | CLI | An image file (read-only), and its raw conversion |
| `vms/<vm>/` | daemon | A VM: `vm.json` (its record), disk, cloud-init ISO, logs (`serial.log`, backend and gvproxy logs), and `running.json` while it runs |
| `sandboxes/<name>.<id>.json` | daemon | OpenShell name and ID, token hash, repository, agent and provider |
| `policies/<sandbox>.yaml` | CLI | The sandbox's generated OpenShell policy |
| `build/<image>/` | CLI | The build context a sandbox image was last built from |
| `daemon.log` | daemon | The log of a daemon started in the background |

Files are written atomically (`paths::write_atomic`, `write_json`), so a
reader never sees a partial file. A VM name is `<vm>` for a host VM and
`<vm>.<sandbox>` for a sandbox's VM; VM records refer to the image's
sha256, which keeps that image data from being pruned.

### Runtime: `$XDG_RUNTIME_DIR/multibox/`, or `/tmp/mbox-<uid>/`

Sockets and locks that don't outlive their processes, in a directory
checked to be the user's own with mode 0700 (the access control for the
daemon's unix socket). Paths are kept short for macOS's 104-byte socket
path limit.

- `daemon.sock`, `daemon.lock`
- `vms/<vm>/`: a VM's sockets (gvproxy's, qemu's QMP)

### In a sandbox

- The repository is cloned into the sandbox user's home directory, on a
  branch named after the task.
- `/tmp/mbox-net/`: the network agent's lock, log and per-VM gvproxy
  sockets.
- The daemon's address and the token are in the environment
  (`MBOX_DAEMON_ADDR`, `MBOX_DAEMON_TOKEN`).

## Concurrency

Blocking I/O and OS threads throughout; there is no async runtime.

### The daemon

- **One thread per connection**, on both listeners. A request's thread
  does the work, sending progress as it goes, plus a keepalive thread
  writing to the same connection (replies go through a mutex). Streams
  (VM ports) use a thread per direction.
- **Background threads**: the TCP listener, the reconcile loop (every
  30 s, using `openshell sandbox list`), and a signal handler that shuts
  everything down.
- **Per VM**: a reaper thread that waits for the hypervisor to exit and
  removes the VM from the table of running VMs, so the table is always the
  truth; and relay threads moving frames between the VM and gvproxy,
  restarting gvproxy (or, for a sandbox's VM, accepting a new link from the
  sandbox) when it goes away.
- **Locking** (`vm/manager.rs`, `sandbox/table.rs`): a per-VM lock
  serializes operations on one VM. Operations on different VMs run in
  parallel. A quota lock covers checking and applying sandbox limits so
  concurrent creates or starts can't both fit. Mutexes guard the running
  and pending VM tables. The sandbox table's mutex also covers writes to
  the registry and publication of sandbox-owned VMs. A generation counter and
  condition variable wake the sandboxes' watch requests when VMs start or
  exit. Shutdown, startup and reconciling act on many VMs at once with
  scoped threads.
- **Single instance**: an exclusive `flock` on `daemon.lock`. At startup,
  the daemon stops VMs that a crashed daemon left behind (from their
  `running.json`).

### Between processes

- Host CLI commands don't lock against each other: files are replaced
  atomically, and the last writer wins (e.g. two concurrent edits of
  `multibox.toml`).
- The daemon is the sole writer of `sandboxes/`. The host CLI reads
  registrations and matches both name and ID against OpenShell to find
  sandboxes using an agent or provider.
- The daemon owns `vms/`; host commands read VM records but change VMs
  only through daemon requests.
- Sandbox state is OpenShell's. multibox doesn't watch it continuously:
  the daemon polls it to reconcile VMs.
- In a sandbox, the network agent is a single instance (a lock file under
  `/tmp/mbox-net/`), started by any `mbox vm` command that finds it
  missing; it holds one watch connection to the daemon and runs threads
  per VM for its relays and heartbeats.

### The CLI

Single-threaded and sequential.
