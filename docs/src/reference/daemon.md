# Daemon

The mbox daemon runs [virtual machines](virtual-machines.md): it is the parent process of
every VM's hypervisor, and `mbox vm` commands, on the host and in sandboxes, ask it to
create, start, stop and delete VMs. There is one daemon per user.

The daemon is started in the background when an `mbox vm` command needs it and it isn't running.
A sandbox can't start it, so start it on the host (`mbox daemon run`) before using VMs
from a sandbox. There is no system service for it yet.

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
the next one stops any VMs left behind when it starts.

While it runs, the daemon also stops and deletes the VMs of sandboxes that have stopped
or been deleted (see [Lifecycle](virtual-machines.md#lifecycle)).

## Upgrading

A running daemon keeps running the `mbox` it was started from. After installing a new `mbox`,
restart the daemon:

```sh
mbox daemon stop    # also stops all VMs
mbox daemon run
```

Commands run on the host warn when the daemon is from a different build than they are.

## Access

On the host, commands reach the daemon through a Unix socket in a directory only the
user can access.

Sandboxes reach it over TCP, on port 29348 of the host (`host.openshell.internal` from the sandbox).
Each sandbox authenticates with a token that `mbox sandbox create` generates for it and passes in its
environment; a token only gives access to its own sandbox's VMs.
Startup requires both the host Unix socket and port 29348 on all addresses. A bind
failure exits the daemon and identifies the listener in its log.

## Files

`~/.local/share/multibox/daemon.log`
: The log of a daemon started in the background.

`~/.local/share/multibox/sandboxes/<sandbox>.json`
: A sandbox's registration: a hash of its token, and its repository.

`$XDG_RUNTIME_DIR/multibox/`, or `/tmp/mbox-<uid>/` if `XDG_RUNTIME_DIR` isn't set
: The daemon's socket (`daemon.sock`), lock file, and VMs' runtime files.

## See also

[Virtual Machines](virtual-machines.md), [Sandboxes](sandboxes.md)
