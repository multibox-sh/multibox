# Daemon

The mbox daemon runs [virtual machines](virtual-machines.md): it is the parent process of
every VM's hypervisor, and `mbox vm` commands, on the host and in sandboxes, ask it to
create, start, stop and delete VMs. There is one daemon per user.

`mbox sandbox create` and host VM commands start the daemon in the background when
needed. If it stops while a sandbox exists, run `mbox daemon run` on the host to
restore VM access from that sandbox.

## Commands

<div class="cli-docs">

### `daemon run` {#daemon-run}

Start the daemon in the background.

```
mbox daemon run [OPTIONS]
```

|                |                                                                    |
| -------------- | ------------------------------------------------------------------ |
| `--foreground` | Run in the foreground, logging to standard error, instead          |

In the background, the daemon is detached from the terminal and logs to `daemon.log`
(see [Files](#files)). If it is already running, `daemon run` does nothing.

### `daemon stop` {#daemon-stop}

Stop the daemon and all VMs.

```
mbox daemon stop
```

### `daemon status` {#daemon-status}

Show whether the daemon is running.

```
mbox daemon status
```

If it's running, this shows its process ID and build, the running VMs, and where it logs;
otherwise it exits with status 1.

</div>

## VMs and the daemon

VMs only run while the daemon does. When the daemon exits, on `mbox daemon stop` or on
`SIGTERM`, `SIGINT` or `SIGHUP`, it shuts down all VMs first. If the daemon crashes,
the next one stops any VMs left behind when it starts. Startup also removes incomplete VM
directories that have no VM record.

At startup and while it runs, the daemon checks OpenShell. It stops the VMs of sandboxes
that have stopped and deletes the VMs of sandboxes that have been deleted
(see [Lifecycle](virtual-machines.md#lifecycle)).

## Upgrading

A running daemon keeps running the `mbox` it was started from. After installing a new `mbox`,
restart the daemon:

```sh
mbox daemon stop    # also stops all VMs
mbox daemon run
```

Commands run on the host warn when the daemon is from a different build than they are.

Recreate any sandboxes that predate daemon registration ([#80](https://github.com/multibox-sh/multibox/pull/80)).
First, run `mbox vm list` on the host. If you reuse both the sandbox name and the VM
name, creating the new VM replaces the old VM's disk without prompting. Remove old VMs
you no longer need with `mbox vm delete <vm>.<sandbox>`.

## Access

On the host, commands reach the daemon through a Unix socket in a directory only the
user can access.

Sandboxes reach it over TCP, on port 29348 of the host (`host.openshell.internal` from the sandbox).
Each sandbox authenticates with a token that `mbox sandbox create` generates for it and passes in its
environment; a token only gives access to its own sandbox's VMs.

## Files

`~/.local/share/multibox/daemon.log`
: The log of a daemon started in the background.

`~/.local/share/multibox/sandboxes/<name>.<id>.json`
: The sandbox's OpenShell name and ID, token hash, repository, agent and provider.

`$XDG_RUNTIME_DIR/multibox/`, or `/tmp/mbox-<uid>/` if `XDG_RUNTIME_DIR` isn't set
: The daemon's socket (`daemon.sock`), lock file, and VMs' runtime files.

## See also

[Virtual Machines](virtual-machines.md), [Sandboxes](sandboxes.md)
