# VMs as sandbox fixtures

A sandbox can create and manage its own VMs and use them as test fixtures.
The first target is testing machine management over SSH: "can our MCP
server manage a RHEL system properly?"

## Scope

- **Low-level mechanism.** The agent can:
  - create a VM from a predefined image (from `mbox vmimage list`)
  - modify it however it likes over ssh
  - delete it
  - later (future work): snapshot it and restore from a snapshot
- **Standard guests.** The guest should be a normal OS install, with no
  significant changes for the sandbox's sake. Networking should look more
  or less normal (virtio-net with DHCP and a default route), not something
  specialized like vsock-only.
- **Not in scope for now:**
  - VM-to-VM networking
  - OS-development workflows (bootc, systemd system extensions)
  - sharing VMs between sandboxes, or lending host VMs to a sandbox

## Threat model

Once a sandbox can ssh into a VM, the VM is exactly as untrusted as the
sandbox. With today's networking (vfkit `nat`, libvirt `network=default`):

- the VM has unrestricted egress, so `ssh vm curl ...` bypasses the
  sandbox's network policy
- the VM can reach the host, the LAN and the VPN, including the mbox
  daemon (though the daemon's token check still protects it)
- all VMs share one bridge, so a sandbox's VM can reach the user's VMs and
  other sandboxes' VMs

After the krunkit switch (Plan of work, step 1), each VM gets its own
host-side gvproxy instead of a shared bridge, so VMs no longer share a
network. Egress is still unrestricted, though, and gvproxy's default NAT
maps its host address to the host's `127.0.0.1`. So a VM can reach host
loopback services, including any localhost port forwards into other VMs.

So **network isolation is required before the feature counts as complete.**
Other parts can work first with the existing networking, and isolation can
come after.

**Done in step 4.3:** a sandbox's VMs are networked only through a
gvproxy inside the sandbox, so their egress is governed by the sandbox's
policy, and they can't reach the host, the LAN or other VMs.

## Decisions so far

- **Sandbox identity is not the sandbox name.** VMs belong to something
  unique to the sandbox: the UUID `id` that OpenShell already provides
  (see R4).
- **Lifecycle:**
  - when a sandbox stops, its VMs are stopped. The disks stay; nothing else
    is kept.
  - when a sandbox is deleted, its VMs are deleted
  - changing sandboxes directly with `openshell` isn't supported, except
    maybe through a "reconcile" pass that cleans up VMs whose sandbox is gone
  - sandboxes created before this feature exist don't need VM access
- **VMs may be shut down without warning.** The agent must handle that and
  restart them (`vm start`) when needed.
- **Reboots are done from the host side** (`mbox vm restart`, or its
  in-sandbox equivalent). Under krunkit a reboot inside the guest stops
  the VM (R7); the agent's skill/docs need to say this.
- **The daemon owns all VMs as its children** (see Q1). All `mbox vm`
  commands go through it, host-level VMs included. When the daemon exits
  or restarts, it shuts its VMs down, so the only state that survives is
  on disk.
- **Daemon autostart:** a LaunchAgent / systemd user unit is the eventual
  plan, but not up front. Until then the daemon is started by hand (or by
  the CLI), and there are known gaps, e.g. a sandbox can't create VMs while
  the daemon isn't running.
- **Quotas:**
  - each sandbox has its own limits on VM count, memory and disk
  - one global setting in `multibox.toml` gives the per-sandbox limits
    that apply to every sandbox; overriding them for one sandbox at
    sandbox create is future work
  - the user isn't notified when a sandbox creates a VM
- **Visibility:**
  - sandbox VMs appear in `mbox list` with their owning sandbox
  - ssh into them from the host is nice to have, and can be dropped if
    it's tricky: the user can always ssh from inside the sandbox. A future
    `mbox connect <vm>` would open an interactive session by whatever
    means works.
  - VMs aren't shared between sandboxes
- **Credential passing:** a per-sandbox token in `--env` (or
  `--env-from`). OpenShell can only inject credentials into HTTP-based
  protocols, and the token only covers that sandbox's VMs, so it's fine for
  the sandbox to hold it.
- **SSH keys:** the create request carries the sandbox's public key. The
  user's key could be added too, if ssh from the host is supported.
- **Host keys:** low priority. Checking stays off, as it is now for
  `*.mbox.test`.
- **RHEL credentials in the VM:**
  - the org ID and activation key are fairly guessable, but even so the
    cloud-init ISO shouldn't stay attached after the first boot. Today it's
    attached on every boot (`vfkit.rs`, `libvirt.rs`).
  - the copy cloud-init keeps under `/var/lib/cloud` should be removed
  - after that, only the entitlement client certs remain in the VM. Their
    being exfiltrated is a minor concern.
- **A host-side RHEL repo proxy** (caching, registration on the host) is
  interesting but separate. See "Proxy for RHEL packages" in
  [future-work.md](../future-work.md).

## Plan of work

### Initial epoch: move to the long-term VM architecture

Switch up front to the pieces we'll support long term, so we aren't
working around oddities of ones we won't (especially libvirt, which doesn't
fit the daemon-owns-children model).

1. **vfkit → krunkit**, keeping the current structure (no daemon).
   - krunkit has no built-in NAT (vfkit's `virtio-net,nat`). Its only
     networking is `virtio-net,type=unixstream|unixgram` (or the
     vfkit-compatible `unixSocketPath=`). So **every VM gets a host-side
     gvproxy from this step on**, launched alongside krunkit; gvproxy exits
     when its stream closes, so the two live and die together. This is how
     podman machine uses krunkit.
   - That gives one network model everywhere, VM → gvproxy, with only
     gvproxy's location differing (host for plain VMs, sandbox for attached
     VMs). Make this an explicit goal of the step.
   - The VM's IP is no longer reachable from the Mac, so `mbox vm
     ssh-proxy` goes through gvproxy's `/tunnel` endpoint on its services
     socket (verified in R7).
   - Keep raw disks with APFS clones; qcow2 under krunkit doesn't survive
     a hard kill (R7).
   - `stop` becomes REST Stop, then a timeout, then SIGKILL. krunkit treats
     SIGTERM as a hard kill (R7).
   - Log the guest console to a file (`virtio-serial,logFilePath=`), and
     add `console=hvc0` to the guest kernel command line so it captures
     more than the login prompt.
   - Leave the cloud-init ISO off after the first boot (R5), since the
     launch arguments are being rewritten anyway.
   - Add `mbox vm restart` (stop, then start). A reboot inside the guest
     stops the VM (R7), so reboots are done from the host side.

   **Done (2026-11-26)**, tested end to end with RHEL 10.2: create, ssh
   (including starting a stopped VM), restart, graceful stop, delete.
   - Code: `src/vm/krunkit.rs` (backend), `src/vm/gvproxy.rs` (launching
     gvproxy, `/leases`, `/tunnel`; independent of krunkit, for reuse by
     qemu), `src/vm/process.rs` (detached processes, pid checks).
   - krunkit gets gvproxy's connection as fd 3 (`fd=3`), as the daemon
     will hand it a socketpair. Pids and the REST port are in
     `running.json` in the VM directory.
   - gvproxy's sockets are in a runtime directory,
     `$XDG_RUNTIME_DIR/multibox` or `/tmp/mbox-<uid>` (0700, checked),
     because `$TMPDIR` and the data directory are too long for macOS's
     104-byte socket paths with a 63-character VM name.
   - The guest network is `192.168.200.0/24` for every VM.
   - First-boot detection (R5): cloud-init's last `runcmd` is
     `sync && echo mbox-cloud-init-done > /dev/hvc0`. At the next start,
     mbox finds the marker in `serial.log`, sets `provisioned` in
     `vm.json`, and leaves the ISO off from then on.
   - `console=hvc0` is added with grubby from cloud-init. It takes effect
     from the second boot, and RHEL's grubby replaced the image's
     `console=tty0 console=ttyS0` rather than adding to them.
   - Not done: cleaning up `/var/lib/cloud` in the guest (R5). obj.pkl is
     rewritten at the end of the cloud-init stage, so removing it from
     `runcmd` might not work.

   New findings:
   - **krunkit's REST server needs the request in one write.** A
     `POST /vm/state` whose body arrived in a separate segment was
     accepted but did nothing.
   - **krunkit's `--restful-uri` is TCP only** (`tcp://localhost:<port>`).
     A unix socket isn't supported, so any local process can stop a VM.
   - **`virtio-serial,logFilePath=` truncates the file** at each launch.
   - **gvproxy's `/tunnel` says `OK` before it knows the guest accepted.**
     If nothing is listening, the stream then just closes. ssh-proxy waits
     for the first byte (sshd's banner) and retries if the stream closes.
2. **The daemon, owning VMs as children; remove libvirt/virsh support.**
   - `mbox vm` becomes a client of the daemon.
   - Hand krunkit its network socket with `virtio-net,...,fd=` (a
     socketpair from the daemon), so there's no socket path and nothing to
     reconnect.
   - A solid shutdown path (REST Stop, timeout, then kill), since every
     daemon restart shuts down every VM.
   - Orphan cleanup at startup: krunkit doesn't exit when its network peer
     goes away, so VMs left by a crashed daemon keep running without
     networking until the new daemon stops them (R7).
   - No autostart yet (see Decisions); the CLI can start the daemon on
     demand or tell the user to.
   - Linux stops working here until step 5. Keep it compiling (`cargo
     check`/clippy for a Linux target) and keep macOS-specific code behind
     the backend/platform layer.

   **Done (2026-11-26)**, tested end to end: create, ssh, restart, delete;
   killing gvproxy (restarted, ssh works again within seconds); SIGTERM
   and `mbox daemon stop` (VMs shut down first); SIGKILL of the daemon
   (the next daemon stops the orphaned krunkit); two clients autostarting
   at once.
   - Code: `src/daemon/` (server, client with autostart, protocol),
     `src/vm/manager.rs` (the VM table, per-VM operation locks, a reaper
     thread per VM), `src/vm/netrelay.rs` (the frame relay).
   - Host clients use a unix socket, `daemon.sock` in the 0700 runtime
     directory, with no token. The TCP listener and per-sandbox tokens
     come with step 4.
   - Protocol: one JSON request line per connection; the daemon answers
     with progress `message` lines, then `ok` or `error`. `connect` (used
     by `mbox vm ssh-proxy`) becomes a raw stream after `ok`. A protocol
     version mismatch is refused. A different build (version plus the
     executable's mtime and size) only gets a warning.
   - std threads throughout, plus `signal-hook`; no async runtime.
   - Network: krunkit gets one end of a socketpair as fd 3. The daemon
     relays whole frames between it and a host gvproxy, and restarts
     gvproxy if it dies, dropping frames meanwhile. Throughput through
     the relay is ~220 MB/s, against ~300 MB/s direct (R7).
   - The daemon is autostarted by `mbox vm` commands (`mbox daemon run
     --foreground` in the background, logging to `daemon.log` in the data
     directory). Later, `mbox daemon run` itself was made to start it that
     way, and the daemon gets a session of its own (`setsid`): it shuts
     down on SIGHUP, which closing the terminal could send.
     `mbox list` doesn't start it: without a daemon every VM is stopped.
   - The daemon takes an flock on `daemon.lock` in the runtime directory,
     so only one runs.
   - libvirt is removed, and VM commands fail on Linux. The krunkit code
     is plain unix and still compiles there.

   New findings:
   - **A restarted gvproxy has no DHCP leases**, so looking the guest up
     in `/leases` failed until the guest renewed. So gvproxy now gets a
     config file (`-config`) with a static lease for the VM's MAC: the
     guest is always `192.168.200.2`. With a config file, gvproxy adds no
     default lease or ssh port forward of its own.
   - **On macOS, `setsockopt` fails with EINVAL once the peer has
     closed.** That's what happens when gvproxy's `/tunnel` says `OK` but
     the guest isn't listening yet, so the ssh-proxy retry loop treats it
     as "not yet".
   - **A guest in early boot ignores REST Stop** (logind isn't running
     yet), so stopping a VM seconds after it started waits the full 30 s
     and then kills it.
3. **qemu on macOS with gvproxy, as a documented experimental config
   option.** `qemu-system-aarch64 -accel hvf` with `-netdev stream` to
   gvproxy is the Linux path minus KVM, so it keeps us close to working
   Linux support, and it tests that the daemon's backend abstraction really
   holds two backends. See R8.

   **Done (2026-11-26)**, tested end to end with RHEL 10.2: a qemu VM and
   a krunkit VM running at once under one daemon; create, ssh, reboot
   inside the guest, restart, delete; orphan cleanup of both after a
   daemon SIGKILL. Throughput through the relay is ~230 MB/s, about the
   same as krunkit.
   - Select it with `mbox config set vm.backend qemu`. The backend is
     chosen at create time and kept in `vm.json`, so existing VMs keep
     theirs.
   - Code: `src/vm/machine.rs` has everything that isn't
     hypervisor-specific: gvproxy and the relay, the socketpair on fd 3,
     `running.json`, first-boot detection, connect, and orphan stops.
     `krunkit.rs` and `qemu.rs` only build the command line, create the
     disk and request a shutdown. `Backend` in `src/vm/mod.rs` dispatches
     between them, and `Stopper` (krunkit REST port or qemu QMP socket)
     is kept in `running.json` so orphans can be stopped gracefully.
   - qemu-specific choices: a qcow2 overlay backed by the image (no raw
     conversion or APFS clone; qemu's qcow2 is safe against kills), the
     edk2 firmware via `-bios` (no persistent EFI variables, like
     krunkit), `virtconsole` for `hvc0`, `-netdev stream` with
     `addr.type=fd`, and QMP `system_powerdown` on a socket in the
     runtime directory to stop it (graceful in ~1.5 s).
   - Differences from krunkit: a reboot inside the guest really reboots,
     with the ISO still attached until the next start (cloud-init is
     disabled by then, so it's harmless). The guest NIC is `enp0s1`
     (virtio-net-pci), not `eth0`.

### Step 4: attached VMs

Network isolation is no longer a separate later step: after the initial
epoch every VM already uses gvproxy, so attached VMs mainly move gvproxy
into the sandbox and relay its stream.

1. Daemon support for sandbox-scoped VMs:
   - create, start, stop, restart, delete and list, scoped by sandbox
     identity
   - the per-sandbox token
   - quotas
   - ssh streams through the daemon

   **Done (2026-11-27)**, tested end to end from the host acting as a
   sandbox (`MBOX_DAEMON_ADDR=127.0.0.1:29348` plus a token registered for
   an existing sandbox): token check, binding the id, create, `vm list`,
   ssh by `<vm>.mbox.test`, and a stale VM hidden and then deleted after
   the registration was given a new id.
   - Naming: a sandbox's VM `<vm>` is `vms/<vm>.<sandbox name>/` on disk
     and `<vm>.<sandbox>` to host commands. `vm.json` has an `owner` with
     the sandbox's OpenShell id and name. The whole key is limited to 63
     characters (socket paths). Host VMs can't have a `.` in their names.
   - No ssh from the host into a sandbox's VMs: after 4.3 the host has no
     path to them (Q5), so `connect` from the host refuses them, and
     `mbox list` shows no address for them. The host can still list, stop,
     restart and delete them.
   - Stale VMs: a VM whose owner id isn't the requesting sandbox's is
     invisible to it. When a sandbox creates a VM whose key is taken by a
     stale one, the stale one is stopped and deleted first. Stale VMs with
     other names wait for the reconcile pass (4.2).
   - Tokens (`src/daemon/registry.rs`): `mbox sandbox create` mints a
     token and writes its sha256 to `sandboxes/<name>.json` in the data
     directory directly (the daemon needn't be running), replacing any
     earlier registration of the name. The sandbox gets
     `MBOX_DAEMON_ADDR=host.openshell.internal:<port>` and
     `MBOX_DAEMON_TOKEN` with `--env` (plus `--no-credential-warnings`);
     the token is hidden in the echoed command line. On the token's first
     use, the daemon looks up the id with `openshell sandbox get` and
     records it: while that sandbox exists, the name can't be reused.
   - Transport: the daemon also listens on TCP `0.0.0.0:29348` (fixed,
     since it's also in the sandbox policy); if it can't bind, host VMs
     still work. A TCP client
     sends its token as a line by itself (at most 256 bytes, within 10 s)
     before the request, and nothing else is read until it checks out
     (sha256 compared in constant time). Sandboxes can't use `status` or
     `shutdown`. The protocol is otherwise unchanged, so no version bump.
   - Client: with `MBOX_DAEMON_ADDR` and `MBOX_DAEMON_TOKEN` set, `mbox
     vm ...` talks TCP with the token and never starts a daemon. That's
     the basis for the in-sandbox client (Q4). New `mbox vm list`.
   - Quotas (`sandbox_vms.max_count` 3, `max_memory_mib` 8192,
     `max_disk_gib` 60): count and disk are checked at create, and memory
     (4 GiB per running VM, now `MEMORY_MIB`) at every start. A
     manager-wide lock covers checking and acting. Disk is allocated blocks
     in the VM directory, so blocks an APFS clone shares with its image
     count too (R6).
2. Sandbox integration:
   - the in-sandbox client (and relay)
   - token and identity at `mbox sandbox create`
   - stopping and deleting VMs with the sandbox
   - the reconcile pass

   **Done (2026-11-27).**
   Tested end to end with a sandbox created from the new image (with
   `openshell sandbox create --detach` and a hand-registered token):
   `mbox vm list`/`create` inside it (through the `mbox-daemon` policy
   entry), the ssh key generated on first use, `ssh fixture.mbox.test`,
   `dnf install` and egress from the VM (still the host gvproxy), and the
   VM and token deleted within a poll after `openshell sandbox delete`.
   - Client (Q4, option 3): `client/`, a separate crate (its own
     `[workspace]` and Cargo.lock) whose binary is `mbox` in the sandbox,
     with `vm list|create|start|stop|restart|delete|ssh-proxy`. It shares
     `src/daemon/protocol.rs` via `#[path]`, and depends only on anyhow,
     clap, serde and serde_json. Its sources are embedded in the host mbox
     as part of the image context, and a first Containerfile stage
     (`FROM ${BASE_IMAGE} AS client`, Fedora's cargo) builds it; the
     layers that use it come last, so changes don't redo the agent
     installs. A cold build of that stage takes a few minutes. CI checks
     the crate too.
   - In the image: `/usr/local/bin/mbox`, `openssh-clients`, an ssh config
     for `*.mbox.test` (ProxyCommand `mbox vm ssh-proxy`, no host key
     checking), `/etc/mbox/vms.md` for the agent, pointed at from
     `~/.claude/CLAUDE.md` and `~/.codex/AGENTS.md`. The client generates
     `~/.ssh/id_ed25519` when it first creates a VM.
   - Policy: `mbox_daemon` allows `/usr/local/bin/mbox` to
     `host.openshell.internal:29348` with `protocol: tcp` and `tls: skip`.
   - Reconcile: the daemon polls `openshell sandbox list` every 30 s (only
     while any sandbox VM or token exists). Running VMs whose sandbox isn't
     in the `Ready` phase are stopped. VMs whose sandbox id isn't listed
     are stopped and deleted, and so are their tokens. A token never
     used is kept for a day unless a sandbox has its name (`sandbox create`
     may still be running). A failed list does nothing. Caveat: if
     `openshell` starts talking to a different gateway, every sandbox looks
     gone.
   - **Any phase but `Ready` stops the sandbox's VMs.** VMs take a lot of
     memory, and OpenShell leaves sandboxes in states they never get out
     of: a `Completed` sandbox (main process exited) can do nothing more,
     even with its containers still up, and an `Error` one has to be
     started again. A gateway hiccup could stop VMs needlessly, but they
     are just started again (by `ssh` or `mbox vm start`). Tested by
     posing as an `Error` sandbox: its VM was stopped at the next poll.
     Revisit if specific cases turn out to need otherwise.
3. Networking: gvproxy in the sandbox, with the daemon relaying the VM's
   stream to it (Q7).

   **Done (2026-11-27)**, tested end to end with a sandbox from the new
   image: a VM registered with Red Hat and ran `dnf install` through the
   sandbox's gvproxy; `www.example.com`, `www.redhat.com` (not in
   policy), `1.1.1.1`, the podman machine gateway and the daemon port (via
   gvproxy's host address) were all refused; NTP was denied. gvproxy and
   the agent both have the sandbox's init as parent. Killing gvproxy, or
   the agent (restarted by the next `mbox vm` command), the VM's network
   came back within seconds. Deleting the sandbox deleted the VM.
   - The network agent (`client/src/net.rs`): every in-sandbox `mbox vm`
     command except stop and delete makes sure `mbox vm net-agent` is
     running (an flock on `/tmp/mbox-net/agent.lock`; started with
     `setsid -f`, so its parent is init and it gets no other process's
     endpoints). It keeps a `watch` connection to the daemon, which sends
     the sandbox's running VMs (name and MAC) whenever they change and
     every 10 s; the agent sends a line every 5 s, so the daemon notices
     a dead watcher.
   - For each running VM, the agent opens a `network` connection, then
     starts a gvproxy (`setsid -f`, environment cleared, so no token; in
     `/tmp/mbox-net/<vm>/`, with the same subnet and static lease as on
     the host) and relays frames between them. When either side ends, it
     starts over with a new gvproxy; when the daemon refuses the link (the
     VM stopped), the relay ends, and the watch starts a new one if the
     VM runs again.
   - On the daemon side, a sandbox VM's netrelay has no gvproxy; each
     `network` connection replaces the previous one (`netrelay::Link`),
     and frames are dropped while there's none. Both ends send a
     heartbeat (an empty frame) every 5 s and drop a link silent for
     20 s, though in practice a close did come through promptly.
   - ssh: the in-sandbox `ssh-proxy` asks the daemon to start the VM, then
     goes through the local gvproxy's `/tunnel`; the daemon refuses
     `connect` for sandbox VMs. ssh is fast (no daemon in the path).
   - Policy: `vm_rhel` gives gvproxy `subscription.rhsm.redhat.com` and
     `cdn.redhat.com`, both `tls: skip`. Anything else a test needs (PyPI,
     a git host) has to be added there. The image installs Fedora's
     `gvisor-tap-vsock` (`/usr/libexec/podman/gvproxy`, not a symlink).
   - The protocol is now version 2 (`watch`, `network`).
   - **No VM starts without its network.** Before starting a sandbox's
     VM, the daemon lists it (as pending) in the sandbox's watch and waits
     up to 30 s for the agent's `network` link; otherwise the start fails,
     saying the agent didn't connect. Found in testing: an agent that
     never connected left a VM booting for 16 minutes with no network, so
     cloud-init's registration failed for good. So a VM started from the
     host (`mbox vm start <vm>.<sandbox>`) needs the agent running in the
     sandbox (any in-sandbox `mbox vm` command starts it).
   - **A daemon that isn't running is reported, not waited on.** Through
     OpenShell, connecting to the daemon's port succeeds even when the
     daemon isn't running; then the connection either hangs or closes.
     (An agent started before the daemon hung for good in its first
     request, which is how the VM above lost its network.) So the daemon
     now sends a `keepalive` reply line as soon as it has a request and
     every 5 s until the final reply, and sandbox clients give up after
     10 s without a line, saying the daemon isn't responding. The agent
     retries every 2 s, so it connects within seconds of the daemon
     starting. The protocol is version 3.
   - A protocol mismatch from a sandbox says the sandbox needs to be
     recreated (its client is in its image), not that the daemon should be
     restarted.
   - `mbox sandbox build-image <project>` builds the image without
     creating a sandbox (useful for testing).
4. Future work: snapshot and restore.

### Step 5: Linux again

qemu-kvm with `-netdev stream` to gvproxy, reusing the step 3 backend.

This is being developed from a multibox sandbox, in a Fedora dev VM with
nested virtualization (see [multibox-in-multibox.md](multibox-in-multibox.md)
and [developing-in-a-sandbox.md](../developing-in-a-sandbox.md)). What's
known so far, from the research for that (R1 in multibox-in-multibox.md):

- The qemu backend refuses to run off macOS ("qemu VMs are only supported
  on macOS for now", `qemu::check_prerequisites`); that check goes, and
  `accel()` already picks `kvm` on Linux. The firmware lookup already
  includes Fedora's paths.
- On aarch64, KVM guests need `-M virt,gic-version=3,its=off`, at least
  nested on Apple silicon: with qemu's default GICv2 the guest stalls
  immediately (the host has no GICv2 emulation), and with the ITS (MSIs)
  it hangs once it probes PCI devices. Check whether `its=off` is needed
  on non-nested Linux hosts, or only nested.
- Fedora's `/usr/share/edk2/aarch64/QEMU_EFI.fd` is a debug build that
  floods the serial console and boots slowly; `QEMU_EFI.silent.fd` is next
  to it, and is the better default where it exists.
- In the dev VM, `mbox vmimage import-attached` imports the attached Fedora
  image in place (`/dev/vdb`, holding the image's qcow2 file), and the qemu
  backend's overlay uses it as a qcow2 backing file; that was tried by hand
  with `qemu-img`.
- A full L2 boot of Fedora 45 (cloud-init done) took about 16 s of guest
  uptime, 70 s wall-clock with the debug firmware.
- The daemon on Linux has no service manager integration yet; in the dev VM
  it's started by hand (`mbox daemon run`).

**Done (2026-11-30)** for aarch64, tested in a Fedora 45 dev VM nested on
Apple silicon (the first work done from a multibox sandbox), with
OpenShell 0.1.10. Host VMs in the dev VM: create, ssh, restart, stop, start
by ssh, reboot inside the guest, `daemon stop`, and orphan cleanup after a
daemon SIGKILL. Attached VMs, from an inner bare sandbox: create, ssh
(29 s from create), `dnf install` through the mirror, `www.example.com`
refused, restart, stop and start by ssh, the network back within seconds
of killing the sandbox's gvproxy, and the VM deleted 35 s after the
sandbox was. An inner VM's `192.168.200.2` doesn't clash with the dev VM's
own (R6 in multibox-in-multibox.md).
- `qemu.rs`: the macOS-only check is gone, and `/dev/kvm` is checked
  instead. On aarch64 Linux the machine is `virt,gic-version=max,its=off`
  (`max` rather than `3`, so a GICv2-only host still works). Fedora's
  `QEMU_EFI.silent.fd` is preferred: the L2 guest reaches multi-user in
  13 s of guest time, and ssh works about 15 s after the start.
- **Orphaned qemu processes weren't recognized on Linux**: `process::check`
  compared `ps -o comm=` with the program name, and Linux truncates comm to
  15 bytes (`qemu-system-aar`). It now reads `/proc/<pid>/exe` there. Also,
  a start overwrote an orphan's `running.json` and then removed it when it
  failed (the orphan held the disk's lock), losing track of the orphan; a
  start now stops any orphan first.
- `registry.fedoraproject.org` redirects blobs to
  `cdn.registry.fedoraproject.org`, which `vm-egress:fedora-registry` now
  includes. The earlier research used a host-level dev VM, so it hadn't
  come up.

Still open:
- Whether `its=off` is needed on a Linux host that isn't nested: no such
  host here. It costs little (INTx instead of MSIs for virtio).
- x86_64 is untested. `-bios OVMF_CODE.fd` probably doesn't boot on
  Fedora (the split OVMF build wants pflash); it may need
  `-drive if=pflash` with a copy of `OVMF_VARS.fd`.
- `--nested` is still krunkit-only ("Nested VMs need the krunkit backend").
  On Linux it would be KVM's nesting (`-M virt,virtualization=on` on
  aarch64, given a host with `kvm-arm.mode=nested`; on x86 just `-cpu
  host`).
- multibox leaves the host 4G, so an 8G Linux host (or dev VM) can't run a
  VM with the default 4G.

## Open questions

### Q1 - does `mbox vm` always use the daemon?

**Decided: yes, and the daemon is the direct parent of every VM process.**
Network path for an attached VM: VM binary → daemon → in-sandbox relay →
gvproxy → OpenShell → destination.

The alternative was VMs with their own lifecycle, as today: a per-VM
babysitter launches the VM binary, owns its network socket (vfkit and
krunkit can't reconnect), and exits with the VM, while the daemon only
relays (or hands the sandbox connection to the babysitter with
SCM_RIGHTS). VMs would then survive daemon restarts, and `mbox vm` could
work without the daemon.

Why the daemon owns the children:
- **One owner of the truth.** The daemon knows exactly which VMs are running
  (SIGCHLD), with no pid files, stale records or locking between the CLI
  and the daemon. Quotas and stop-with-the-sandbox are checked in one place.
- **The simplest restart model.** When the daemon restarts it shuts down
  its VMs, so the only state is on disk. Keeping VMs alive across a restart
  (re-exec keeping the children, or a babysitter left over from an older
  version) means one version of the code inheriting live processes set up
  by another. Its assumptions could be wrong, and the version A → version B
  paths would be hard to test.
- **No hybrid.** The same architecture applies to all VMs, including
  host-level ones without sandboxed networking.

The costs, accepted:
- A daemon crash takes down every VM.
- Every `mbox vm` command needs the daemon, which brings autostart (deferred,
  see Decisions) and CLI/daemon version skew.
- On Linux, VMs sit in the daemon's cgroup, so a systemd unit needs
  `KillMode` thought through (step 5).

### Q2 - Unix domain socket or well-known port?

Should the daemon listen on a fixed port or on a Unix domain socket?

**Port** is much more natural for OpenShell: `host.containers.internal` is
governed by network policy like any other destination. A Unix socket means
working at the OpenShell driver level, and some drivers (microvm) may not
support it at all.

Advantages of a Unix socket:
- probably faster, though that likely doesn't matter
- access control doesn't rest entirely on credentials
- there could be several daemons, one per sandbox (if there were a reason)

**Leaning:** a port. Setting it up through a LaunchAgent and
systemd-user/dbus-user (eventually; see Decisions) would take away much of
the uncertainty about being able to bind it.

**Binding 0.0.0.0 is acceptable.** Access control is the per-sandbox
token, checked in the first message (the first JSON-RPC message, or the
`Authorization:` header if the protocol is HTTP-based). Anyone on the LAN
or in a VM who can reach the port gets nothing without a token. The care
needed:

- cap the size of the first, unauthenticated message, and time out
  connections that don't send it promptly
- don't parse or act on anything before the token check passes
- compare tokens in constant time

A narrower bind address (whatever `host.containers.internal` reaches) would
be good defense in depth, if it's easy to find on each platform (R3). It
isn't required.

### Q3 - protocol: raw TCP or WebSocket?

The connection needs to carry:
- request/response messages (JSON-RPC or REST): list images, create,
  delete, and so on
- raw streams for the ssh proxy
- raw streams for VM networking (see Q7)

What OpenShell v0.1.4 does (R2, from source):
- **Raw TCP works.** A sandbox process can open raw TCP to
  `host.containers.internal:<port>` given an endpoint with that host and
  port plus `protocol: tcp` (or `tls: skip`).
- **`Upgrade` isn't blocked everywhere.** It's refused (403) on `graphql`,
  `mcp` and `json-rpc` endpoints, but allowed on `rest` and `websocket`
  endpoints. h2c upgrade is refused everywhere.
- **`allow_uninspected_credentials`** only matters for endpoints that carry
  provider credentials. Ours wouldn't.
- Since the token is passed in `--env`, the advantage of an HTTP-based
  protocol (OpenShell injecting the credential) goes away.

**Leaning:** raw TCP. For example, a small framed protocol: send one JSON
request; for a stream request, the connection becomes the raw stream after
the response. Each stream is a new connection. HTTP + `Upgrade` on a `rest`
endpoint would also work, if HTTP turns out to be more convenient.

### Q4 - how does VM management work from inside the sandbox?

#### Option 1

The normal `mbox` binary respects, say, `MBOX_REMOTE_LOCATION` and
`MBOX_REMOTE_TOKEN` environment variables.

That seems to cause significant build and release problems, especially if
we want to keep to the single-binary idea.

#### Option 2

A stdlib-only Python or shell script. (A shell script probably means the
protocol isn't JSON-RPC.) Netcat could perhaps be used for the ssh and
network proxying.

A bit ugly, but not too bad if the scope is small. Python is fine for an
ssh ProxyCommand, but may be slow for relaying VM network traffic.

#### Option 3

A separate Rust binary.

Ship Cargo.toml, Cargo.lock and main.rs embedded in the mbox binary, using
only serde, serde_json and clap. A multi-stage build of the sandbox image
(`FROM rust ... AS build`) can then compile it. `image.rs` already builds
the image on the host from embedded files.

- Pros: one language, and the protocol definitions can be shared.
- Cons: the host has to download a Rust image.
- Later: release builds from CI could embed the binary, or download a
  hash-pinned version.

#### Consideration: policy is keyed on the binary

OpenShell network policy is keyed on (binary, endpoint):
- **Python client:** the policy allowing the daemon's port has to name
  `/usr/bin/python3`, which lets any Python script in the sandbox connect.
  The token still guards the daemon, but this is coarser.
- **Dedicated binary:** gets its own policy entry. Same for gvproxy (Q7).

#### Consideration: the agent is the main user

A skill or doc describing the commands matters more than CLI polish.

### Q5 - how does ssh from the sandbox reach the VM?

There are two candidates:
- **Through the daemon:** the in-sandbox client asks the daemon for an ssh
  stream to `<vm>:22`, used as a ProxyCommand. This works with today's
  networking, so it can come before isolation.
- **Through gvproxy, if gvproxy runs in the sandbox (Q7):** gvproxy can
  forward guest ports, so the sandbox could reach the VM's sshd without
  going through the daemon.

ssh from the host into a sandbox VM is optional (see Decisions). If the
VM's only network is a gvproxy inside the sandbox, the host has no direct
path to it. If host access is wanted, it would need `openshell sandbox exec`, or
the daemon asking the sandbox's client to open a reverse stream.

### Q6 - naming

- **Collisions:** VM names from different sandboxes need to be kept apart
  in the global namespace. For example, store `<sandbox>--<vm>` and let the
  sandbox see only `<vm>`.
- **Hostname from the host:** something like `<vm>.<sandbox>.mbox.test`?
- **Name reuse:** if a sandbox is recreated with the same name, its VMs
  belong to the new identity (see Decisions). What happens to stopped VMs
  left over from the old sandbox, and does the reconcile pass delete them?

### Q7 - network isolation

The goal is networking that looks normal to the guest (virtio-net, DHCP),
where egress is governed by the sandbox's OpenShell policy and the VM can't
reach the host, the LAN or other VMs.

#### Preferred: gvproxy inside the sandbox

- The sandbox runs its own gvproxy. The daemon connects the VM's virtio-net
  to it over a stream.
- gvproxy uses gVisor's userspace network stack and opens one ordinary
  socket (`net.DialTimeout`) per guest TCP connection. OpenShell checks
  these connections like any other binary's, and rules can be written for
  the gvproxy binary specifically.
- The VM can't reach the host, the LAN or other sandboxes' VMs, except
  where the policy allows. OpenShell blocks private ranges by default and
  never allows loopback or link-local.
- This fits the lifecycle: VMs lose networking when the sandbox stops,
  and they get stopped then anyway.

The R1 research and spike confirmed this works. What it needs:
- **Guest DNS through gvproxy.** The guest gets this automatically via
  DHCP. Any name resolves to a placeholder address, but only connections
  to names in policy are allowed.
- **`tls: skip` on gvproxy's endpoints.** No CA is needed in the guest,
  and client certificates to the RHEL CDN work.
- **gvproxy configured to:**
  - use a subnet that doesn't clash with podman machine's
- **Care with process ancestry.** See R1. Launching through `openshell
  sandbox exec` with `setsid` gave a clean ancestry in the spike.
- **A host side that owns the VM's network socket for the VM's life**,
  with the sandbox side reconnecting as needed. See "Spike results" in R1.

#### Fallback: a forked gvproxy on the host

- Fork gvproxy so that it makes no general outbound connections. Instead,
  specific `<ip>:<port>` addresses on the gvproxy network map to outgoing
  connections from gvproxy: to an IP address or, more usefully, to a Unix
  domain socket on the host.
- Run an HTTP proxy on the host behind one of those mappings. It could be
  general (like iron-proxy) or specific (just for package installation).
- Configure the VM to use that proxy for packages.

This creates a second policy system alongside OpenShell's, and needs
changes to the guest's configuration (proxy settings). gvproxy in the
sandbox is distinctly better if it works, because all the policy and
isolation is configured in one place.

A local gvisor-tap-vsock patch started down a different route, an outbound
allowlist (`stack.outbound`). It was set aside in favor of the mapping
approach above.

#### Linux

libvirt is being dropped (Plan of work, step 2). On Linux, qemu-kvm with
`-netdev stream` to gvproxy (step 5) uses the same model as macOS.

## Research needed

### R1 - is gvproxy compatible with the OpenShell sandbox network?

This decides the network design.

**Status:** source research done. Sources:
- gvisor-tap-vsock at `v0.9.0-18-gd63575d7`, which is upstream plus the
  local outbound-policy patch
- OpenShell at `v0.1.4`, the installed version

Conclusion: **compatible, with configuration**, confirmed by the spike
(see "Spike results" below). A few details below from the source reading
turned out differently in practice; the spike results take precedence.

#### How OpenShell enforces egress

- **No network namespace.** The podman container runs with no networks
  (`nsmode=none`). There's no nftables and no `HTTPS_PROXY`.
- **seccomp user notification on `socket`, `connect`, `bind` and `send*`.**
  An in-sandbox broker creates every AF_INET socket itself, bound to `lo`.
- **On `connect()`:**
  1. The calling thread blocks while the supervisor evaluates policy for
     (binary, destination).
  2. If allowed, the socket is connected to a 127.0.0.1 relay listener,
     and the supervisor dials the real destination.
  3. If denied, `connect()` gets `EACCES`.

  So gvproxy's dials are policed like any other binary's.
- **Endpoints** can be hostnames, IP literals or CIDRs (`allowed_ips`).
  - private ranges are blocked by default
  - loopback, link-local and 0/8 are never allowed
  - `0.0.0.0/0` is rejected
- **DNS:**
  - `/etc/resolv.conf` points to a policy DNS relay at `127.0.0.53`
  - it answers with synthetic addresses in `198.18.0.0/15`, TTL ≤ 30s. In
    practice it answers *every* name and logs names outside the policy as
    `policy_dns_ineligible`; the connection is what gets refused.
  - AAAA queries get an empty answer
  - a later `connect()` to a synthetic address is mapped back to the
    hostname for the policy check
- **UDP:** only to loopback and the DNS relay. Any other UDP gets `EACCES`.
- **Binary identity:**
  - comes from `/proc/<tid>/exe` (fine for multi-threaded Go) plus an
    ancestor walk
  - a policy entry matches the exe *or any ancestor*
  - sha256 is trust-on-first-use, kept in memory
  - the comment in `containers/sandbox/policy.yaml` about `/proc/net/tcp`
    is out of date
- **TLS is terminated by default, even without `protocol:`.** Only
  `tls: skip` passes it through untouched. The terminating proxy doesn't
  forward client certificates.
- **Allowed by the sandbox:**
  - AF_UNIX (stream, dgram, socketpair)
  - binding and listening on loopback TCP
  - socket files in `/tmp`
- **Blocked by the sandbox:**
  - AF_VSOCK, raw and ICMP sockets
  - binding to anything other than loopback
  - `memfd_create`, `io_uring`, user namespaces

#### What gvproxy does

- **TCP:** one `net.DialTimeout` to the guest's destination IP per guest
  connection. NAT is applied first, and link-local is refused. A denied
  dial resets the guest's connection.
- **UDP:** one connected socket per guest flow.
- **ICMP:** echo only, through unprivileged ICMP sockets, opened per
  packet. Under OpenShell those fail, so ping from the guest fails, but
  gvproxy doesn't.
- **DNS server** at the gateway:
  - A, CNAME, MX, NS, SRV and TXT go through the system resolver
  - other types (including AAAA) are forwarded over UDP to the
    `/etc/resolv.conf` servers
  - answers have **TTL 0**, so the guest won't cache past OpenShell's 30s
    synthetic-address lifetime
  - static zones can be configured
  - the upstream can't be set separately
- **No privileges needed:** no tun device, raw sockets or capabilities.
- **DHCP** provides a gateway, DNS, MTU and search domains, so a stock RHEL
  image with NetworkManager should just work.
- **Guest-facing transports:**
  - `-listen-qemu` (unix or tcp; 4-byte big-endian length prefix)
  - `-listen-stdio` (2-byte little-endian length prefix)
  - `-listen-vfkit` (`unixgram`, one frame per datagram, optional `VFKT`
    magic)
  - `-listen-bess`
  - vpnkit
- **Guest ports can be exposed on a unix socket** (`/forwarder/expose`,
  `/tunnel` on the API socket) without binding host ports. This is useful
  for ssh to the VM from inside the sandbox (Q5).
- **Packaging:** Fedora's `gvisor-tap-vsock` package installs
  `/usr/libexec/podman/gvproxy`.

#### End-to-end flow (inferred)

1. The guest resolves `cdn.redhat.com` through gvproxy's DNS.
2. gvproxy asks `127.0.0.53` (UDP to loopback, allowed) and gets a
   `198.18.x.y` address back.
3. The guest connects to that address.
4. gvproxy dials it, and OpenShell checks (`cdn.redhat.com`, gvproxy).
5. With `tls: skip`, the guest's TLS, including entitlement client certs,
   passes through untouched.

A guest that uses a hard-coded resolver (e.g. 8.8.8.8) fails, since
external UDP is denied. NTP fails too, which is harmless.

#### Configuration this implies

- **A separate `network_policies` entry for gvproxy:**
  - the binary is `/usr/libexec/podman/gvproxy`
  - endpoints by hostname, all with `tls: skip`
  - for RHEL: the CDN and subscription endpoints (registration happens
    from cloud-init at first boot, through gvproxy)
- **Keep gvproxy's default NAT** (`hostIP → 127.0.0.1`). The guest can
  reach services on the sandbox's loopback. That's intended: it matches
  how `mbox vm` VMs reach the host today, and it can be useful. The
  sandbox boundary is the container plus its attached VMs. (It also
  exposes the DNS relay and OpenShell's relay listeners. That's not worth
  upfront work now; revisit if it turns out to matter.)
- **Use a different guest subnet.** gvproxy's default `192.168.127.0/24`
  contains podman machine's host gateway (`192.168.127.254`) on macOS.
- **Watch process ancestry.** Since a policy entry matches any ancestor,
  gvproxy can use every endpoint allowed to any process it descends from:
  - if the agent's shell starts it, the VM gets the agent's endpoints
    (e.g. the inference API)
  - if the mbox client starts it, the VM can reach the daemon port
    (still guarded by the token)

  Options:
  - detach gvproxy (double fork / `setsid`, so it's reparented and has no
    interesting ancestors)
  - start it from the host with `openshell sandbox exec`, which is outside
    the agent's process tree. With `-listen-stdio`, the exec session's
    stdin/stdout could even carry the frames, with no in-sandbox relay.
    Whether that's binary-clean and fast enough is unknown.

#### Plumbing

- **In the sandbox:** gvproxy listens on a unix socket in `/tmp` (qemu
  framing), or on stdio. The relay is the in-sandbox client, splicing a
  daemon stream onto it.
- **On the macOS host (krunkit):** the daemon gives krunkit one end of a
  socketpair (`virtio-net,type=unixstream,fd=`). If krunkit's stream
  framing matches qemu's, the daemon just splices; otherwise it converts
  (R7). (With vfkit, as in the spike, it was a `unixgram` socket and
  datagram ↔ frame conversion.)
- **qemu (macOS experimental, Linux):** `-netdev stream` speaks qemu framing
  natively.
- **The data path:**
  1. guest → krunkit → daemon → TCP via podman machine
  2. → OpenShell relay (one userspace copy)
  3. → gvproxy
  4. → OpenShell relay
  5. → the internet

  Throughput is unknown but probably fine for package installs.

#### Spike results (2026-11-25)

**gvproxy in the sandbox works end to end.**

Setup:
- macOS host, OpenShell 0.1.4, Fedora 44 `gvisor-tap-vsock` 0.9.0
  (`/usr/libexec/podman/gvproxy`)
- a stock RHEL 10.2 cloud image under vfkit

The chain:
1. the guest's virtio-net
2. vfkit, over `unixgram`
3. a Python relay on the host (datagrams ↔ 4-byte-length frames), on
   `127.0.0.1:17777`
4. podman machine and OpenShell, through to socat in the sandbox
5. gvproxy (`-listen-qemu unix:///tmp/gv.sock`)

| Check | Result |
|---|---|
| gvproxy under seccomp | Runs fine, no privileges. Launched via `openshell sandbox exec` + `setsid`, its parent is PID 1 (the supervisor), so its ancestry is clean. |
| DHCP / DNS in the guest | NetworkManager got `192.168.200.2`, with DNS at the gvproxy gateway. No guest changes were needed. |
| First-boot registration (cloud-init `rh_subscription`) | Worked through gvproxy; OpenShell logged `gvproxy -> subscription.rhsm.redhat.com:443` ALLOWED. |
| `dnf install` from the RHEL CDN (`tls: skip`) | Worked; entitlement client certs pass through. |
| Allowed host (`www.example.com` 443 `tls: skip`, 80 `protocol: tcp`) | 200 |
| Host not in policy (`www.redhat.com`) | Connection refused in the guest; OpenShell logged `gvproxy -> www.redhat.com:443 DENIED`. |
| Direct public IP (`1.1.1.1:443`) | Refused (DENIED) |
| Private IP (podman machine gateway `192.168.127.254:22`) | Refused (DENIED) |
| Sandbox loopback via `hostIP` (`192.168.200.254:8000` → `127.0.0.1:8000`) | Works |
| UDP to 8.8.8.8:53, NTP (chronyd), ping | All fail, as expected. gvproxy logs the denied UDP dials. |
| Throughput | `dnf download firefox` (123 MiB) at ~30 MiB/s, with the Python relay at ~34% CPU. Fine for package installs. |
| Restarting gvproxy and its relay with the VM running | The VM recovers within seconds, *provided the host side keeps vfkit's socket* (see below). |

**What the spike found:**
- **gvproxy exits when its VM-facing stream closes.**
  - Each stream drop means starting a new gvproxy. That's cheap, and the
    guest's existing TCP connections reset.
  - The in-sandbox relay should connect to the host *before* connecting to
    gvproxy's socket, or a failed host connect kills gvproxy.
- **The host side must own the VM's network socket for the VM's lifetime.**
  - vfkit keeps sending to the socket it first connected to.
  - Once the relay's `unixgram` socket was replaced (even at the same
    path), vfkit's frames never arrived, and the VM had to be restarted.
  - So the daemon binds the socket when it starts the VM, keeps it open,
    and accepts new sandbox-side streams onto it, dropping frames while
    none is connected. With krunkit (streams, not datagrams) the same rule
    applies to its stream socket.
- **The host-side close isn't seen by the sandbox side.** When the host
  relay was killed, socat and gvproxy in the sandbox stayed up. The
  in-sandbox relay needs keepalives or a heartbeat to notice a dead stream
  and reconnect.
- **Relay endpoint policy:**
  - **Use a hostname.** `protocol: tcp` endpoints must be hostnames, not
    IP literals.
  - **Don't use `host.containers.internal`.** It's in the sandbox's
    `/etc/hosts` (as `192.168.127.254`), so clients connect to the IP and
    policy matching by hostname fails.
  - **Use `host.openshell.internal`.** It isn't in `/etc/hosts`, so it
    resolves through policy DNS, and it reached the host's `127.0.0.1` on
    macOS.
  - **It needs `tls: skip`.** Without it, OpenShell holds the stream while
    waiting for the client to speak first, and frames from the host side
    never arrived.
- **Policy binaries are canonical paths.** `/usr/bin/socat` is a symlink to
  `/usr/bin/socat1`, and only the latter matches. A dedicated relay binary
  avoids that kind of surprise.
- **Policy DNS answers *any* name with a placeholder address.** It logs
  names outside the policy as `policy_dns_ineligible`, and connections to
  them are refused. So it's the TCP check that enforces policy, not DNS.
  (This corrects the source reading above.)
- **`openshell sandbox exec` can't carry the frames.** Piped stdin is
  buffered with a 4 MiB limit, so `-listen-stdio` over exec is out. The
  relay has to be a network stream to the daemon.
- **`openshell policy update` can't add a binary to an existing
  endpoint.** Use `openshell policy set` with the full file, or remove the
  rule and recreate it.

**Still unknown:**
- Linux host behavior (qemu `-netdev stream`, rootless podman's host
  gateway)
- how many concurrent VMs and streams this scales to
- **an unexplained stall.** After about two hours idle, the VM stopped
  sending frames to the host relay:
  - vfkit and its socket were intact
  - frames to the VM were still accepted
  - a new sandbox-side stream didn't help
  - a fresh boot of the VM fixed it

  Candidates: the guest hung, the host slept, or vfkit's datagram path
  wedged. There was no guest console output to tell. Worth watching for
  once the real daemon exists. Logging the guest console would help.

The spike setup (Containerfile on top of the sandbox image, policy
additions, gvproxy YAML config, ~90-line Python relay) was throwaway and
has been deleted. Everything needed to reproduce it is described above.

### R2 - raw TCP, WebSocket and Upgrade through OpenShell

**Status:** answered from OpenShell v0.1.4 source (see Q3). Confirm when
building the daemon.

- **Raw TCP** to `host.containers.internal:<port>` is allowed with an
  endpoint for that host and port plus `protocol: tcp`. Add `tls: skip` if
  the server speaks first.
- **Gateway aliases** (`host.containers.internal`,
  `host.openshell.internal`, `host.docker.internal`) are pinned to the
  trusted host-gateway IP; on macOS that's the podman machine's host
  address, which reaches the host's `127.0.0.1`.
  - **Use `host.openshell.internal`.** The spike found
    `host.containers.internal` and `host.docker.internal` in the sandbox's
    `/etc/hosts`, so clients connect by IP and a hostname endpoint doesn't
    match. `host.openshell.internal` goes through policy DNS and works.
  - **Raw TCP to the daemon needs `tls: skip`** whenever the host side may
    send first (true for the VM network stream).
- **`Upgrade`** is refused on `graphql`, `mcp` and `json-rpc` endpoints and
  allowed on `rest` and `websocket`.
- **`allow_uninspected_credentials`** isn't needed for an endpoint that
  carries no provider credentials.

### R3 - what the daemon should bind to (low priority)

Binding 0.0.0.0 with a token check is acceptable (Q2), so this is only
about defense in depth.

- **macOS:** what address does `host.containers.internal` reach on the host
  through the podman machine's gvproxy? Is it loopback?
- **Linux:** the same question for rootless podman with pasta, and for any
  other network mode OpenShell uses.
- Is there one bind address that works on each platform and isn't reachable
  from the LAN or from VMs?

### R4 - sandbox identity

**Mostly answered (OpenShell v0.1.4):**
- `sandbox list -o json` and `sandbox get -o json` include a stable
  gateway UUID `id`, along with `labels` and `annotations`.
- `sandbox create --label k=v` is the only create-time option; there's no
  annotation flag. Labels can be filtered with `list --selector`.
- Inside the sandbox, `OPENSHELL_SANDBOX_ID` is set and can't be
  overridden.
- So VMs can be keyed on the OpenShell ID. mbox mints the token before
  `sandbox create` (it goes in `--env`), then binds it to the ID once the
  sandbox exists. A label could mark sandboxes mbox manages.

**Still open:**
- How does the daemon learn that a sandbox stopped or was deleted? Polling
  `openshell sandbox list`, events, or only through `mbox sandbox` commands
  plus the reconcile pass?

### R5 - detaching the cloud-init ISO

- **krunkit and qemu:** the device list is set at launch, so leaving the
  ISO off from the second start is straightforward. (libvirt, being
  dropped, would have needed `virsh change-media --eject`.)
- How does mbox know the first boot (and registration) has finished? It
  needs to be finished *and synced*: the R7 spike lost cloud-init's
  `authorized_keys` to a hard kill shortly after first boot. Options:
  cloud-init's final stage signals the host (a `phone_home`-style request
  to gvproxy's host address, or a line on `hvc0`), or keep attaching the ISO
  until a successful ssh login has seen `cloud-init status` done.
- Also clean up `/var/lib/cloud/instance/user-data.txt` in the guest
  (runcmd).

### R6 - quotas and resource accounting

- How do we measure disk use for APFS clones and qcow2 overlays? Allocated
  blocks, not apparent size.
- What should the default per-sandbox limits be (VM count, total memory
  across the sandbox's VMs, total disk across the sandbox's VMs)?

### R7 - krunkit (step 1)

**Status:** spiked 2026-11-26. **No blockers; use the podman installer's
krunkit.** That's krunkit 1.3.2 at `/opt/podman/bin/krunkit` (libkrun 1.19,
bundled in `/opt/podman/lib`), with gvproxy 0.9.0 alongside. Podman machine
itself runs on this krunkit. It ignores `--bootloader` (it always boots
with its bundled EFI).

Setup: the stock RHEL 10.2 aarch64 KVM image, a NoCloud ISO from `hdiutil`,
gvproxy started with `-listen-qemu unix://…`, `-services unix://…` and
`-ssh-port -1`. A launcher connected to gvproxy's socket and passed that
connection to krunkit as `virtio-net,type=unixstream,fd=3,mac=…`, the way
the daemon would hand over one end of a socketpair.

| Check | Result |
|---|---|
| Network framing | `type=unixstream` uses qemu's framing (4-byte big-endian length per frame, from libkrun source), so it talks to `gvproxy -listen-qemu` directly. |
| `fd=` handoff | Works. |
| DHCP, DNS, egress | The guest got `192.168.127.3` (gvproxy reserves `.2` for its own default lease), with DNS at the gateway. HTTPS out works. With gvproxy on the host, UDP works too (chronyd synced). |
| Throughput | ~300 MB/s from a host-local HTTP server, through gvproxy's host address. |
| Booting qcow2 directly (`format=qcow2`) | Works, including the image's compressed clusters and a `qemu-img resize`d disk (growpart ran). **But see the hard-kill finding below.** |
| Booting raw (`format=raw`, APFS clone as today) | Works. |
| cloud-init ISO as `virtio-blk` | NoCloud found it (`DataSourceNoCloud [seed=/dev/vdb]`). |
| Second boot without the ISO | Works. |
| ssh from the host | Works through gvproxy's services socket: `POST /tunnel?ip=<guest>&port=22` on `-services` replies with a bare `OK` and then becomes a raw stream to the guest's port. That's an ssh ProxyCommand with no host port. The guest IP comes from `GET /leases`, or from a static lease. |
| Stop via `--restful-uri` (`POST /vm/state {"state":"Stop"}`) | Graceful: a full orderly guest shutdown, then krunkit exits (~2 s), and gvproxy exits when its stream closes. |
| Console log (`virtio-serial,logFilePath=`) | Only the getty login prompt arrives: the device is the guest's `hvc0`, and the image's kernel command line is `console=tty0 console=ttyS0`. Adding `console=hvc0` (e.g. grubby from cloud-init) should bring kernel and boot messages; not tested. |

**Findings that affect the design:**
- **qcow2 isn't safe against a hard kill.** After SIGKILL during heavy
  guest writes, `qemu-img check` found 4 refcount errors ("data may be
  corrupted, or further writes to the image may corrupt it") and leaked
  clusters. libkrun's qcow2 code (the `imago` crate) evidently keeps
  metadata updates in memory. **Keep raw disks with APFS clones**, as the
  vfkit backend does now. A raw disk killed mid-write booted fine, with
  only an XFS log recovery.
- **SIGTERM is a hard kill.** krunkit installs no signal handler, so
  SIGTERM ends it immediately (exit 143). Today's `stop` sends SIGTERM, so
  it has to change to the REST Stop, then a timeout, then SIGKILL.
- **Stop is a "restart key", and reboot and poweroff look the same.**
  - libkrun's REST Stop presses a gpio-keys `KEY_RESTART`. logind handles
    it as a reboot. libkrun treats both PSCI `SYSTEM_RESET` and
    `SYSTEM_OFF` as "shutdown", so krunkit exits 0 either way.
  - So **a reboot inside the guest stops the VM**, and the daemon can't
    tell a reboot from a poweroff by exit status.
  - **Decided:** don't try to detect it. Reboots are done from the host
    side with `mbox vm restart` (and its in-sandbox equivalent), and the
    agent's skill/docs say so. If it's ever needed, the kernel's final
    console line (`reboot: Restarting system` vs `reboot: Power down`,
    with `console=hvc0`) or an upstream libkrun change could tell them
    apart.
  - A guest configured with `HandleRebootKey=ignore` wouldn't stop on
    REST Stop, so the timeout-then-SIGKILL fallback is needed regardless.
- **krunkit survives losing its network peer.** When gvproxy was killed,
  krunkit kept running and logged tx errors. So VMs don't die with the
  daemon: a crashed daemon leaves orphan krunkits with dead networking.
  On startup, the daemon has to find them (per-VM pid file checked against
  the process name, as now) and stop them. They have no network, but REST
  Stop still works, so it can be graceful.
- **Unsynced first-boot state can be lost.** A raw VM SIGKILLed seconds
  after its first boot lost cloud-init's `authorized_keys` write, and
  after that the ISO wasn't attached, so the user was never recreated
  (R5).

### R8 - qemu on macOS (step 3)

- `qemu-system-aarch64` (Homebrew, at `/opt/homebrew/bin`) with
  `-accel hvf` and the edk2 aarch64 firmware Homebrew ships.
- `-netdev stream` to gvproxy (`-listen-qemu`), either connecting to a
  socket or given an fd by the daemon.
- Which pieces of the backend are qemu-specific versus macOS-specific, so
  that step 5 is mostly swapping `hvf` for `kvm`?

**Answered by step 3.** Almost nothing in the qemu backend is
macOS-specific:
- `accel()` (`hvf` vs `kvm`) and the firmware search, which already lists
  Homebrew's `share/qemu`, `/usr/share/qemu` and Fedora's edk2 paths
- the binary and machine type follow the architecture
  (`qemu-system-aarch64`/`virt` or `qemu-system-x86_64`/`q35`), though
  x86_64 is untested
- outside the backend: `hdiutil` vs `xorriso` for the ISO (both still in
  `cloudinit.rs`), and gvproxy's location (`gvproxy::exe` already lists
  `/usr/libexec/podman/gvproxy`)

So step 5 is mostly removing the "macOS only" check in
`qemu::check_prerequisites` and testing: KVM access, x86_64 firmware, and
`process::check` and `ps` on Linux.
