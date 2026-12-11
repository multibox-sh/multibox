# CLI

```
mbox <COMMAND>
```

| Command                                          | Description                                            |
| ------------------------------------------------ | ------------------------------------------------------ |
| [`mbox list`](#list)                             | List sandboxes and VMs                                 |
| [`mbox select`](sandboxes.md#select)             | Pick a sandbox and open it in the terminal             |
| [`mbox connect`](#connect)                       | Open an interactive session in a sandbox or VM         |
| [`mbox sandbox`](sandboxes.md)                   | Manage OpenShell sandboxes                             |
| [`mbox vm`](virtual-machines.md)                 | Manage virtual machines                                |
| [`mbox vmimage`](vm-images.md)                   | Manage VM images                                       |
| [`mbox daemon`](daemon.md)                       | Manage the daemon that runs VMs                        |
| [`mbox config`](configuration.md)                | Get and set values in `~/.config/multibox/multibox.toml` |
| [`mbox feature`](repository-features.md)         | Features for sandbox images and policy                 |
| [`mbox repo`](repositories.md)                   | Manage the repositories sandboxes are created for      |
| [`mbox agent`](agents.md)                        | Manage the agents that run in sandboxes                |
| [`mbox provider`](providers.md)                  | Manage the inference providers agents use              |

`mbox help <COMMAND>...`, or `--help` after any command, describes a command and its options.
`mbox --version` prints the version.

Inside a sandbox, `mbox` is a different program, which manages the sandbox's own VMs;
see [VMs in a sandbox](virtual-machines.md#vms-in-a-sandbox).

## Commands

<div class="cli-docs">

### `list` {#list}

List sandboxes and VMs, with their states. VMs belonging to sandboxes are listed as `<vm>.<sandbox>`.

```
mbox list
```

If the daemon isn't running, VMs are listed as stopped, and the daemon isn't started.

### `connect` {#connect}

Open an interactive session in a sandbox or VM.

```
mbox connect [--agent [--reconnect] | --shell] [--sandbox | --vm] <NAME>
```

|             |                                                                                      |
| ----------- | ------------------------------------------------------------------------------------ |
| `<NAME>`    | A sandbox, a VM, or a sandbox's VM (`<vm>.<sandbox>`, as [`mbox list`](#list) shows it) |
| `--agent`   | Attach to the sandbox's agent (or its shell, without one); the default for a sandbox |
| `--shell`   | Run a new shell in the sandbox, or ssh to the VM                                     |
| `--reconnect` | Attach to the agent again after a detach, while the sandbox is Ready (for terminal windows that close when the attach ends) |
| `--sandbox` | `<NAME>` is a sandbox (when a VM has the same name)                                  |
| `--vm`      | `<NAME>` is a VM (when a sandbox has the same name)                                  |

For a sandbox, this runs `openshell sandbox connect <name>`, or with `--shell`,
`openshell sandbox exec -n <name> -- /bin/bash`. Ctrl-D detaches from the agent, leaving it
running (see [Sandboxes](sandboxes.md#connecting)).

With `--reconnect`, a detach attaches again, after printing a line saying so (which
the replay of the agent's recent output usually draws over), as long as the sandbox is Ready.
It stops when `openshell sandbox connect` exits any other way, or when the terminal is closed.
[`mbox select`](sandboxes.md#select) uses this in the windows it opens: an accidental
Ctrl-D would otherwise close the window, and closing the window is the way to leave.

For a VM, it runs `ssh` as the guest user `mbox`, through [`mbox vm ssh-proxy`](virtual-machines.md#vm-ssh-proxy),
starting the VM if it is stopped. The ssh options for `*.mbox.test` are given on the command line,
so they needn't be in `~/.ssh/config`.

The host can't reach a sandbox's VM, so for one of those it runs `ssh` in the sandbox,
with `openshell sandbox exec`. OpenShell limits what can be sent to a command that way to
4 MiB, which is plenty for typing, but not for pasting large amounts of text, or for copying files.

If a sandbox and a VM have the same name, `--sandbox` or `--vm` says which is meant.

</div>

## Requirements

`mbox` runs `podman`, `openshell`, `git` and (for `mbox select`) `kitten` from the `PATH`.
See [Installation](../installation.md).

## Files

`~/.config/multibox/multibox.toml`
: The [configuration file](configuration.md).

`~/.local/share/multibox/`
: Data: VM images and VMs, sandbox image build contexts and policies, and the daemon's log
and state. `$XDG_DATA_HOME/multibox`, if `XDG_DATA_HOME` is set.

`$XDG_RUNTIME_DIR/multibox/` (or `/tmp/mbox-<uid>/`)
: Sockets and other runtime files for the daemon and VMs.
