# Agents

An agent is a coding agent that runs in sandboxes, set up a particular way: its type
(Claude Code or Codex), and the [inference provider](providers.md) it uses.

A sandbox runs the agent given to [`mbox sandbox create -a`](sandboxes.md#sandbox-create), set
up to use the agent's provider. While the sandbox exists, neither the agent nor its provider
can be deleted.

## Commands

<div class="cli-docs">

### `agent create` {#agent-create}

Create an agent.

```
mbox agent create <--claude-code|--codex> [--provider <PROVIDER>] <NAME>
```

|                         |                                                                       |
| ----------------------- | --------------------------------------------------------------------- |
| `<NAME>`                | Name for the agent, e.g. `claude`                                     |
| `--claude-code`         | [Claude Code](https://claude.com/claude-code)                         |
| `--codex`               | [Codex](https://developers.openai.com/codex)                          |
| `--provider <PROVIDER>` | The inference provider it uses (see [`mbox provider list`](providers.md#provider-list)) |

Exactly one type is required, and for now so is `--provider`. The provider must be one the
agent can use (see [Types](providers.md#types)).

### `agent list` {#agent-list}

List agents, with their types and providers.

```
mbox agent list
```

### `agent delete` {#agent-delete}

Delete an agent.

```
mbox agent delete <NAME>
```

|          |            |
| -------- | ---------- |
| `<NAME>` | Agent name |

An agent that a sandbox was created with can't be deleted until the sandbox is deleted
(with `openshell sandbox delete <name>`).

</div>

## Agent names

An agent name is up to 40 lowercase letters, digits and `-`, not starting or ending with `-`.

## Files

`~/.config/multibox/multibox.toml`
: Agents are stored in `[agents.<name>]` tables, with `type` (`claude-code` or `codex`) and
`provider` keys.

## See also

[Inference Providers](providers.md), [Sandboxes](sandboxes.md), [Configuration](configuration.md)
