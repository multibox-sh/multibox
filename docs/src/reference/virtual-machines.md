# Virtual Machines

A virtual machine is a full operating system install, created from a [VM image](vm-images.md),
running under a hypervisor on the host. VMs are used for testing and experimentation,
by a human on the host, or by an agent in a sandbox, where they serve as test fixtures.

Each VM is an ordinary cloud image, configured at first boot by cloud-init:
it has a user `mbox` that you connect to over ssh, and an ordinary NAT network.
VMs are run by the [mbox daemon](daemon.md), which `mbox vm` commands start when needed.

## Commands

<div class="cli-docs">

### `vm list` {#vm-list}

List VMs, with their state and address.

```
mbox vm list
```

On the host this lists all VMs, including those belonging to sandboxes
(see [VMs in a sandbox](#vms-in-a-sandbox)). If the daemon isn't running, every VM is shown as stopped.

### `vm create` {#vm-create}

Create and start a new VM.

```
mbox vm create [OPTIONS] --image <IMAGE> <SLUG>
```

|                           |                                                                                                       |
| ------------------------- | ----------------------------------------------------------------------------------------------------- |
| `<SLUG>`                  | Name of the VM (also its hostname)                                                                    |
| `-i, --image <IMAGE>`     | Image to create the VM from (see [`mbox vmimage list`](vm-images.md#vmimage-list))                    |
| `-m, --memory <MEMORY>`   | Memory, e.g. `8G` or `6144M`; a plain number is MiB (default: 4G)                                     |
| `--cpus <CPUS>`           | Number of virtual CPUs (default: 2)                                                                   |
| `--disk-size <DISK_SIZE>` | Disk size, e.g. `40G`; a plain number is GiB (default: the image's size)                              |
| `--nested`                | Let the VM run VMs of its own (see [Nested virtualization](#nested-virtualization))                   |
| `--attach-image <IMAGE>`  | Experimental: attach an image as an extra disk (repeatable; see [Experimental](#experimental))        |

A VM name is up to 63 lowercase letters, digits and `-`, not starting or ending with `-`.
The disk can't be smaller than the image; the guest grows its root filesystem to fill it.
Memory must be at least 1 GiB, and leave the host at least 4 GiB; the CPU count can't
exceed the host's.

`vm create` prints the command to connect to the new VM, `ssh <slug>.mbox.test`.
The first boot takes a minute or two, while cloud-init configures the VM
(and registers a RHEL VM with Red Hat).

### `vm set` {#vm-set}

Change a VM's memory or CPUs, from its next start.

```
mbox vm set [OPTIONS] <SLUG>
```

|                         |                                                                   |
| ----------------------- | ----------------------------------------------------------------- |
| `<SLUG>`                | Name of the VM                                                    |
| `-m, --memory <MEMORY>` | Memory, e.g. `8G` or `6144M`; a plain number is MiB               |
| `--cpus <CPUS>`         | Number of virtual CPUs                                            |
| `--restart`             | Restart the VM now if it's running                                |

At least one of `--memory` and `--cpus` is required. The disk size can't be changed.

### `vm start` {#vm-start}

Start a stopped VM.

```
mbox vm start <SLUG>
```

|          |                |
| -------- | -------------- |
| `<SLUG>` | Name of the VM |

### `vm stop` {#vm-stop}

Stop a running VM.

```
mbox vm stop <SLUG>
```

|          |                |
| -------- | -------------- |
| `<SLUG>` | Name of the VM |

The guest is asked to shut down, and killed if it hasn't within 30 seconds.

### `vm restart` {#vm-restart}

Stop a VM and start it again.

```
mbox vm restart <SLUG>
```

|          |                |
| -------- | -------------- |
| `<SLUG>` | Name of the VM |

Under krunkit, a reboot inside the guest stops the VM instead of rebooting it,
so restart VMs with this command.

### `vm delete` {#vm-delete}

Delete a VM and its disk, stopping it first if it's running.

```
mbox vm delete <SLUG>
```

|          |                |
| -------- | -------------- |
| `<SLUG>` | Name of the VM |

### `vm ssh-proxy` {#vm-ssh-proxy}

Connect standard input and output to a VM's ssh port, starting the VM if needed.

```
mbox vm ssh-proxy <HOSTNAME> [PORT]
```

|              |                                       |
| ------------ | ------------------------------------- |
| `<HOSTNAME>` | `<name>.mbox.test`, or just `<name>`  |
| `[PORT]`     | Port to connect to (default: 22)      |

This is meant to be used as an ssh `ProxyCommand`; see [Connecting with ssh](#connecting-with-ssh).
It waits up to two minutes for a booting VM to accept the connection.

</div>

## Connecting with ssh

To connect to VMs by name, add this to `~/.ssh/config`:

```
Host *.mbox.test
    User mbox
    ProxyCommand mbox vm ssh-proxy %h %p
    StrictHostKeyChecking no
    UserKnownHostsFile /dev/null
    LogLevel ERROR
```

(Give the full path to `mbox` if it isn't in ssh's `PATH`.) Then `ssh <name>.mbox.test`
connects to the VM, starting it if it is stopped.

The guest user `mbox` has passwordless `sudo`. Its authorized key is the host user's
`~/.ssh/id_ed25519.pub`, or `~/.ssh/id_rsa.pub` if there's no Ed25519 key; `vm create`
fails if neither exists. The key is set when the VM is created.

Host keys are not managed: each VM generates new ones, so host key checking is turned off
for these hosts.

## Networking

Each VM has its own private network, provided by its own
[gvproxy](https://github.com/containers/gvisor-tap-vsock) process: the guest sees
an ordinary NAT network, with DHCP and DNS at the gateway, and always gets the address
`192.168.200.2`. VMs don't share a network, so they can't reach each other.

The guest's address isn't reachable from the host; connections into the VM,
such as ssh, go through the daemon and gvproxy (`mbox vm ssh-proxy`).

A host VM's outgoing connections are made by gvproxy on the host, so they can reach
whatever the host can. Within the guest, `192.168.200.254` is the host's loopback interface,
so a server listening on `localhost` on the host is reachable from the VM.

The network of a sandbox's VM is restricted; see [VMs in a sandbox](#vms-in-a-sandbox).

## Backends

The hypervisor used for a VM is chosen when it is created, from the `vm.backend`
[configuration](configuration.md) key:

`krunkit`
: The default on macOS. Requires Apple silicon and macOS 14 or later.
Uses the krunkit included with the [podman installer](https://podman.io/) (`/opt/podman/bin`).
Disks are raw files, cloned from the image (an APFS clone, so they initially take no space).
A reboot inside the guest stops the VM.

`qemu`
: The default on Linux, where it needs KVM (`/dev/kvm`). Experimental on macOS.
Requires `qemu-system-aarch64` (or `qemu-system-x86_64`), its UEFI firmware, and `qemu-img`.
Disks are qcow2 overlays on the image.

Every VM also needs `gvproxy`, which is found in podman's install locations or on `PATH`,
and `qemu-img`, to read and convert images. On Linux, creating the cloud-init disk needs `xorriso`.

## Nested virtualization

With `--nested`, the guest gets `/dev/kvm` and can run VMs of its own.
This needs the krunkit backend, on an M3 or later Mac with macOS 15 or later.

## VMs in a sandbox {#vms-in-a-sandbox}

A sandbox can create and manage its own VMs. Inside the sandbox, `/usr/local/bin/mbox`
is a client for the host's daemon, with a subset of the host's commands:

- `mbox vm list`, `create`, `set`, `start`, `stop`, `restart`, `delete` and `ssh-proxy`,
  which work as on the host, but only on the sandbox's own VMs, by the names the sandbox gave them
- `mbox vmimage list`; images can only be added on the host

The sandbox's image includes the `*.mbox.test` ssh configuration, and the sandbox's
own ssh key (`~/.ssh/id_ed25519` in the sandbox, generated on first use) is the authorized key
in its VMs. The agent's instructions in the sandbox describe how to use VMs.

`mbox sandbox create` starts the host daemon. If it stops later, restart it on the host
with `mbox daemon run`.

### How it works

`mbox sandbox create` registers each sandbox with a token, and passes the daemon's address
(`host.openshell.internal:29348`) and the token to the sandbox in the environment
(`MBOX_DAEMON_ADDR`, `MBOX_DAEMON_TOKEN`). The token can only manage that sandbox's VMs.
VMs belong to the sandbox's OpenShell id, not its name, so a new sandbox that reuses a name
doesn't get the old sandbox's VMs.

A sandbox's VM is networked through a gvproxy running inside the sandbox, so its traffic
is subject to the sandbox's network policy. gvproxy is started by a background network agent
(`mbox vm net-agent`) in the sandbox, which any `mbox vm` command starts if it isn't running;
it logs to `/tmp/mbox-net/agent.log`. A VM can't start until the agent has connected its network.

### Network access

A sandbox's VMs can only reach the hosts that the sandbox's
[`vm-egress:` features](repository-features.md) allow (and the Fedora mirror,
if `fedora.mirror` is set). They can't reach the host, the LAN, or other VMs.
Within the guest, `192.168.200.254` is the sandbox's loopback interface, so a server listening
on `localhost` in the sandbox is reachable from the VM.

### On the host

On the host, a sandbox's VMs appear in `mbox list` and `mbox vm list` as `<vm>.<sandbox>`.
The host can stop, change and delete them by that name, but can't connect to them:
the host has no network path to them, only the sandbox does. (Starting one from the host only works
while the sandbox's network agent is running.)

### Lifecycle

Before accepting requests, the daemon checks registered sandboxes with OpenShell.
It stops any VMs left running by the previous daemon and deletes the disks of sandbox VMs
whose owner is no longer registered. If OpenShell is unavailable, the daemon keeps
the registrations and retries on its next poll.

Once running, the daemon waits 30 seconds between checks.

- The VMs of a sandbox that isn't Ready (stopped, failed, ...) are stopped. Their disks are kept.
- Once the daemon observes the sandbox is no longer Ready, new starts fail. A VM
  that is still starting is stopped if its owner is no longer Ready when it launches.
- When a sandbox disappears, the daemon refuses new requests from it. Once its
  authenticated requests have finished, a poll deletes its VMs and releases its name.

### Limits {#sandbox-vm-limits}

Each sandbox's VMs are limited, with these [configuration](configuration.md) keys:

| Key                           | Default | Limit                                         |
| ----------------------------- | ------- | --------------------------------------------- |
| `sandbox_vms.max_count`       | 3       | Number of VMs                                 |
| `sandbox_vms.max_memory_mib`  | 8192    | Total memory of the running VMs, in MiB       |
| `sandbox_vms.max_disk_gib`    | 60      | Disk space allocated to the VMs, in GiB       |

Disk space counts the space actually allocated, so a large sparse disk only counts as it fills up.
A new VM can't be created once the sandbox's VMs reach the disk limit.

A repository can override these for its sandboxes, as
`repos.<repo>.sandbox_vms.max_count` and so on, e.g.:

```sh
mbox config set repos.multibox.sandbox_vms.max_memory_mib 16384
```

## Experimental

`vm create --attach-image <IMAGE>` attaches the named VM image to the VM as an extra disk
(up to 4), for an `mbox` inside the VM to import with
[`mbox vmimage import-attached`](vm-images.md#vmimage-import-attached).
It is used for developing multibox inside a VM. Writes to an attached disk never reach
the stored image.

## Files

`~/.local/share/multibox/vms/<name>/`
: The VM's directory: its record (`vm.json`), disk, and cloud-init ISO (used until the first boot finishes).
A sandbox's VM is in `vms/<vm>.<sandbox>/`.

`~/.local/share/multibox/vms/<name>/serial.log`
: The guest's console (`hvc0`), started afresh on each boot.

`~/.local/share/multibox/vms/<name>/krunkit.log`, `qemu.log`
: Output of the hypervisor.

`~/.local/share/multibox/vms/<name>/gvproxy.log`
: Output of the VM's gvproxy (for a host VM).

## See also

[VM Images](vm-images.md), [Daemon](daemon.md), [Using Virtual Machines](../virtual-machines-intro.md),
[Configuration](configuration.md)
