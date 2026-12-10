# Agents

An agent is a coding agent that runs in sandboxes, set up a particular way: its type
(Claude Code or Codex), and the [inference provider](providers.md) it uses, if any. An agent
without a provider uses your own [login](#logins) to a Claude or ChatGPT subscription.

A sandbox runs the agent given to [`mbox sandbox create -a`](sandboxes.md#sandbox-create), set
up to use the agent's provider or login. While the sandbox exists, neither the agent nor its
provider can be deleted.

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
| `--provider <PROVIDER>` | The inference provider it uses (see [`mbox provider list`](providers.md#provider-list)); without one, the agent logs in |

Exactly one type is required. The provider must be one the agent can use (see
[Types](providers.md#types)).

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

## Logins

An agent without a provider asks you to log in the first time it starts in each sandbox:

- Claude Code asks how to log in, and gives a link to open in your browser, then asks for the
  code the browser shows.
- Codex gives a link and a one-time code to enter at it (`codex login --device-auth`). If the
  login fails, the sandbox starts a shell; run `codex login --device-auth` there, then `codex`.

The login is kept in the sandbox (in `~/.claude` or `~/.codex`) until the sandbox is deleted,
but isn't shared with other sandboxes.

For Codex, only these sandboxes can reach the login's hosts (`auth.openai.com` and
`chatgpt.com`), and only from Codex itself. Claude Code's login uses a host that it needs
with a provider too.

A login exposes more than a provider does. A provider's key never enters the sandbox:
OpenShell adds it to the agent's requests on the way out. A login's tokens are stored in
the sandbox, so the agent, or anything it runs, can read them and send them anywhere the
sandbox's network policy allows, and they stay valid for a long time.

## Agent names

An agent name is up to 40 lowercase letters, digits and `-`, not starting or ending with `-`.

## Files

`~/.config/multibox/multibox.toml`
: Agents are stored in `[agents.<name>]` tables, with `type` (`claude-code` or `codex`) and,
unless the agent logs in, `provider` keys.

## See also

[Inference Providers](providers.md), [Sandboxes](sandboxes.md), [Configuration](configuration.md)
