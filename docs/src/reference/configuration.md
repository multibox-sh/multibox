# Configuration

`mbox` is configured in `~/.config/multibox/multibox.toml`, a [TOML](https://toml.io) file.
Some of the file is managed by `mbox repo` and `mbox vmimage`; the other settings are
changed with `mbox config`, or by editing the file. `mbox` keeps comments and formatting
when it changes the file.

## Commands

<div class="cli-docs">

### `config get` {#config-get}

Print a value. Exits with status 1 if it isn't set.

```
mbox config get <KEY>
```

|         |                                    |
| ------- | ---------------------------------- |
| `<KEY>` | Dotted key, e.g. `fedora.mirror`   |

### `config set` {#config-set}

Set a value, creating tables as needed.

```
mbox config set <KEY> <VALUE>
```

|           |                                   |
| --------- | --------------------------------- |
| `<KEY>`   | Dotted key, e.g. `fedora.mirror`  |
| `<VALUE>` | The value (stored as a string)    |

### `config unset` {#config-unset}

Remove a value, and any tables left empty.

```
mbox config unset <KEY>
```

|         |             |
| ------- | ----------- |
| `<KEY>` | Dotted key  |

</div>

Keys are TOML dotted keys: a part containing `.` or other special characters is quoted,
e.g. `mbox config get 'vmimage."rhel-10.2".description'`.

## Settings

`rhel.org_id`, `rhel.activation_key`
: The Red Hat organization ID and [activation key](https://console.redhat.com/insights/connector/activation-keys)
that RHEL VMs register with. Required to create RHEL VMs. See [VM Images](vm-images.md).

`fedora.mirror`
: A Fedora mirror to use instead of finding mirrors through Fedora's mirror manager: the URL of the
mirror's `linux` directory (containing `releases/` and `updates/`),
e.g. `https://dl.fedoraproject.org/pub/fedora/linux`. Fedora VMs and sandbox
image builds then use this mirror, and sandboxes' VMs may reach it
(see [VM egress](repository-features.md#vm-egress)).

`vm.backend`
: How new VMs are run: `krunkit` (the default on macOS) or `qemu` (the default on Linux, and
experimental on macOS). Existing VMs keep the backend they were created with.
See [Virtual Machines](virtual-machines.md).

`sandbox_vms.max_count`, `sandbox_vms.max_memory_mib`, `sandbox_vms.max_disk_gib`
: Limits on each sandbox's VMs: the number of VMs (default 3), the memory of its running VMs
in MiB (default 8192), and their disk space in GiB (default 60).
See [Limits](virtual-machines.md#sandbox-vm-limits).

`repos.<name>.sandbox_vms.*`
: Overrides of the `sandbox_vms` limits for a repository's sandboxes, e.g.
`mbox config set repos.multibox.sandbox_vms.max_memory_mib 16384`.

## Managed sections

`[repos.<name>]`
: Repositories, managed with [`mbox repo`](repositories.md).

`[agents.<name>]`
: Agents, managed with [`mbox agent`](agents.md).

`[providers.<name>]`
: Inference providers, managed with [`mbox provider`](providers.md).

`[vmimage.<name>]`
: VM images' descriptions and operating systems, managed with [`mbox vmimage`](vm-images.md).

## Files

`~/.config/multibox/multibox.toml`
: The configuration file (`$XDG_CONFIG_HOME/multibox/multibox.toml`, if `XDG_CONFIG_HOME` is set).

## See also

[CLI](cli-overview.md)
