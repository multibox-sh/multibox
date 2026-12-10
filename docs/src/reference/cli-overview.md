# CLI

```
mbox <COMMAND>
```

| Command                                          | Description                                            |
| ------------------------------------------------ | ------------------------------------------------------ |
| [`mbox list`](#list)                             | List sandboxes and VMs                                 |
| [`mbox select`](sandboxes.md#select)             | Pick a sandbox and open it in the terminal             |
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
