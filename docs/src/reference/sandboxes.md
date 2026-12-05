# Sandboxes

A sandbox is an [OpenShell](https://docs.nvidia.com/openshell/) sandbox: a container whose
filesystem and network access are restricted by a policy. `mbox` creates a sandbox for one
task in one [repository](repositories.md): the repository is cloned inside it, on a
new branch named after the task, and a coding agent is started there.

The sandbox's image and policy are generated from its [features](repository-features.md),
and it gets the repository's GitHub token and, if it has an agent, the [inference provider](providers.md)
named `enmaas`. It can create [virtual machines](virtual-machines.md#vms-in-a-sandbox)
of its own.

Once created, a sandbox is an ordinary OpenShell sandbox, and is otherwise managed with
`openshell sandbox` commands.

## Commands

<div class="cli-docs">

### `sandbox create` {#sandbox-create}

Create a new sandbox, and attach the terminal to its agent (or shell).

```
mbox sandbox create [OPTIONS] [REPO/TASK]
```

|                         |                                                                                                       |
| ----------------------- | ----------------------------------------------------------------------------------------------------- |
| `[REPO/TASK]`           | Repository and task name, e.g. `linux-mcp-server/fix-the-bug` (or, with `--no-repo`, the sandbox's name) |
| `-i, --interactive`     | Fill in the details in a form                                                                         |
| `--claude`              | Run Claude Code in the sandbox                                                                        |
| `--codex`               | Run Codex in the sandbox                                                                              |
| `--bare`                | Just a shell                                                                                          |
| `--feature <FEATURE>`   | Add a feature to the sandbox's image and policy (see [`mbox feature list`](repository-features.md#feature-list); repeatable) |
| `--no-default-features` | Leave out the [default features](repository-features.md#available-features)                          |
| `--no-repo`             | A sandbox without a repository; give just a name instead of `<repo>/<task>`                           |
| `-d, --detach`          | Don't attach to the sandbox once it's created; connect later with `openshell sandbox connect <name>`  |

Unless `-i` is given, one of `--claude`, `--codex` or `--bare` is required, along with
`<repo>/<task>`. The form (`-i`) asks for the repository, task name and agent, starting from
whatever was given on the command line.

Without `--detach`, a terminal is needed. Creating the sandbox's image can take some
minutes the first time, or after its features change (see [Images](repository-features.md#images)).

### `sandbox build-image` {#sandbox-build-image}

Build a repository's sandbox image if it's out of date, and print its name.
`sandbox create` does this too; this is for doing it ahead of time.

```
mbox sandbox build-image [OPTIONS] [PROJECT]
```

|                         |                                                                                      |
| ----------------------- | ------------------------------------------------------------------------------------ |
| `[PROJECT]`             | The repository, e.g. `linux-mcp-server` (without one, the image for `--no-repo` sandboxes) |
| `--claude`              | The image for Claude Code                                                            |
| `--codex`               | The image for Codex                                                                  |
| `--bare`                | The image without an agent                                                           |
| `--feature <FEATURE>`   | Add a feature (repeatable)                                                           |
| `--no-default-features` | Leave out the default features                                                       |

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

If the sandbox is restarted, the agent's previous conversation is continued.

A sandbox created with `--no-repo` has no repository and no GitHub token, and starts in an
empty directory.

`openshell sandbox connect <name>` attaches to the agent, and
`openshell sandbox exec -n <name> -- /bin/bash` runs a shell in the sandbox.

To start a new conversation with the agent instead of continuing the previous one (e.g.
when it can't be continued), run `/usr/local/bin/entrypoint.sh --no-resume` from a shell
in the sandbox. It starts the agent in the repository with the sandbox's settings, as when
the sandbox starts; other arguments are passed to the agent.

## Deleting a sandbox

Delete a sandbox with `openshell sandbox delete <name>`. The [daemon](daemon.md) then
deletes its VMs (see [Lifecycle](virtual-machines.md#lifecycle)).

## Files

`~/.local/share/multibox/policies/<sandbox>.yaml`
: The sandbox's generated OpenShell policy.

`~/.local/share/multibox/build/<image>/`
: The build context of the sandbox's image.

## See also

[Repositories](repositories.md), [Repository Features](repository-features.md),
[Virtual Machines](virtual-machines.md#vms-in-a-sandbox), [Terminal Integration](../terminal-integration.md)
