# Sandboxes

A sandbox is an [OpenShell](https://docs.nvidia.com/openshell/) sandbox: a container whose
filesystem and network access are restricted by a policy. `mbox` creates a sandbox for one
task in one [repository](repositories.md): the repository is cloned inside it, on a
new branch named after the task, and a coding agent is started there.

The sandbox's image and policy are generated from its [features](repository-features.md),
and it gets the repository's GitHub token and its [agent's](agents.md) inference provider, if
it has one. Retrieve its active policy with `openshell sandbox get <name> --policy-only`.
It can create [virtual machines](virtual-machines.md#vms-in-a-sandbox) of its own.

Once created, a sandbox is an ordinary OpenShell sandbox, and is otherwise managed with
`openshell sandbox` commands.

## Commands

<div class="cli-docs">

### `sandbox create` {#sandbox-create}

Create a new sandbox, and attach the terminal to its agent (or shell).

```
mbox sandbox create (-a <AGENT> | --no-agent) (-r <REPO> | --no-repo) [OPTIONS] <TASK>
```

|                         |                                                                                                       |
| ----------------------- | ----------------------------------------------------------------------------------------------------- |
| `[TASK]`                | The task, e.g. `fix-the-bug`: the branch, and the sandbox's name after the repository's prefix (with `--no-repo`, the sandbox's whole name) |
| `-a, --agent <AGENT>`   | The [agent](agents.md) to run in the sandbox (see [`mbox agent list`](agents.md#agent-list))          |
| `--no-agent`            | No agent, just a shell                                                                                |
| `-r, --repo <REPO>`     | The [repository](repositories.md) to work on (see [`mbox repo list`](repositories.md#repo-list))      |
| `--no-repo`             | No repository                                                                                         |
| `-i, --interactive`     | Fill in the details in a form                                                                         |
| `--feature <FEATURE>`   | Add a feature to the sandbox's image and policy (see [`mbox feature list`](repository-features.md#feature-list); repeatable) |
| `--no-default-features` | Leave out the [default features](repository-features.md#available-features)                          |
| `-d, --detach`          | Don't attach to the sandbox once it's created; connect later with [`mbox connect <name>`](cli-overview.md#connect)          |

Unless `-i` is given, the task is required, and so are `-a <agent>` or `--no-agent`, and
`-r <repo>` or `--no-repo`, so that a sandbox without an agent or a repository isn't created
by mistake. The form (`-i`) asks for the repository, task name and agent, starting from
whatever was given on the command line; it doesn't support `--no-repo`.

Without `--detach`, a terminal is needed. Creating the sandbox's image can take some
minutes the first time, or after its features change (see [Images](repository-features.md#images)).

The CLI starts or contacts the local daemon, then asks OpenShell to create the sandbox.
It registers the ID returned by OpenShell before attaching or printing the connect command.
If creation succeeds but registration fails, the sandbox stays in OpenShell. Inspect it
with `openshell sandbox get <name>` and delete it with `openshell sandbox delete <name>`
before retrying creation.

### `sandbox build-image` {#sandbox-build-image}

Build a sandbox image if it's out of date, and print its name.
`sandbox create` does this too; this is for doing it ahead of time.

```
mbox sandbox build-image (-a <AGENT> | --no-agent) (-r <REPO> | --no-repo) [OPTIONS]
```

|                         |                                                                                      |
| ----------------------- | ------------------------------------------------------------------------------------ |
| `-a, --agent <AGENT>`   | The image for this agent's type                                                      |
| `--no-agent`            | The image without an agent                                                           |
| `-r, --repo <REPO>`     | The image for this repository                                                        |
| `--no-repo`             | The image for sandboxes without a repository                                        |
| `--feature <FEATURE>`   | Add a feature (repeatable)                                                           |
| `--no-default-features` | Leave out the default features                                                       |

An image depends on the agent's type, not on the agent itself: all of a repository's
Claude Code agents share an image.

### `select` {#select}

Pick a sandbox and open it in the terminal (see [Terminal Integration](../terminal-integration.md)).

```
mbox select --kitty
```

|           |                                                       |
| --------- | ----------------------------------------------------- |
| `--kitty` | Open sandboxes in [kitty](https://sw.kovidgoyal.net/kitty/) windows (required) |

`select` shows a menu of sandboxes; those with open windows are marked, and only
those that are Ready can be opened.
<kbd>Enter</kbd> focuses the sandbox's existing window, or opens a new kitty OS window with
the agent and a shell in the sandbox side by side. <kbd>n</kbd> fills in the
`sandbox create` form, then creates the sandbox in a new window. <kbd>q</kbd> or
<kbd>Esc</kbd> quits.

kitty must allow remote control (`allow_remote_control` and `listen_on` in `kitty.conf`),
and `kitten` must be on the `PATH`.

</div>

## Sandbox names

A repository's sandboxes are named `<prefix>-<task>`, where the prefix is set when
[adding the repository](repositories.md#sandbox-names). A sandbox created with `--no-repo`
is named just `<name>`. Task names and names are lowercase letters, digits and `-`
(not at the start or end), and a sandbox's full name is at most 19 characters.

## Inside the sandbox

When a sandbox starts for the first time, it clones its repository into the working
directory, creates a branch named after the task from the repository's default branch, and
starts the agent there. Commits are made with the `user.name` and `user.email` from the
host's Git configuration (which must be set).

The agent runs without its own permission prompts: the sandbox is what restricts it. The
agent gets standing instructions describing the sandbox: how to work on the task branch,
that the network is restricted, and how to use [VMs](virtual-machines.md#vms-in-a-sandbox).

The agent is set up to use its [inference provider](providers.md), whose key OpenShell adds
to the agent's requests: the key itself isn't in the sandbox. An agent without a provider
asks you to [log in](agents.md#logins) the first time it starts.

A sandbox created with `--no-repo` has no repository and no GitHub token, and starts in an
empty directory.

A sandbox created with `--no-agent` runs a shell instead of an agent.

## Connecting {#connecting}

[`mbox connect <name>`](cli-overview.md#connect) (`openshell sandbox connect <name>`)
attaches to the agent, and `mbox connect --shell <name>`
(`openshell sandbox exec -n <name> -- /bin/bash`) runs a shell in the sandbox. Ctrl-D (or
Ctrl-P Ctrl-Q) detaches from the agent, leaving it running.
In the kitty windows [`mbox select`](#select) opens, a detach attaches again
([`--reconnect`](cli-overview.md#connect)); close the window to leave.

> [!NOTE]
> After Ctrl-D in the menu's shell, a reconnect can leave stray text on the shell's command
> line: the terminal's answers to queries replayed from the agent's earlier output
> ([#65](https://github.com/multibox-sh/multibox/issues/65)).

Exiting the agent doesn't stop the sandbox: a menu offers to continue the conversation,
start a new one (e.g. when the old one can't be continued), or start a shell, which comes
back to the menu when you type `exit` (Ctrl-D detaches instead). Without an agent, exiting
the shell offers a new one. If you attach while the menu is showing, press a key that isn't
a choice to see it again.
The sandbox runs until it's stopped (`openshell sandbox stop <name>`) or deleted; starting
it again with `openshell sandbox start <name>` continues the agent's previous conversation.

Don't suspend the agent with Ctrl-Z: OpenShell doesn't let programs in a sandbox signal a
process group ([openshell#5148](https://github.com/ai-openshell/openshell/issues/5148)),
which suspending and resuming need, so the agent hangs instead. If it happens, press Ctrl-C
to end the agent, then continue the conversation from the menu.

## Deleting a sandbox

Delete a sandbox with `openshell sandbox delete <name>`. The [daemon](daemon.md) then
deletes its VMs and releases the registration. If you recreate the sandbox under the
same name before cleanup finishes, `mbox sandbox create` waits up to two minutes for
the old registration to clear. This also applies to a sandbox that never made a daemon
request. See [VM lifecycle](virtual-machines.md#lifecycle).

## Files

`~/.local/share/multibox/build/<image>/`
: The build context of the sandbox's image.

## See also

[Repositories](repositories.md), [Repository Features](repository-features.md),
[Virtual Machines](virtual-machines.md#vms-in-a-sandbox), [Terminal Integration](../terminal-integration.md)
