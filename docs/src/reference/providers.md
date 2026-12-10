# Inference Providers

An inference provider is a service that agents send their requests to, along with the API
key to use: an Anthropic API key, an OpenAI API key, or Red Hat EnMaas. The key is stored
in OpenShell, which adds it to the agent's requests on their way out of the sandbox, so the
key itself never enters the sandbox.

[Agents](agents.md) are created with the provider they use.

## Commands

<div class="cli-docs">

### `provider create` {#provider-create}

Create an inference provider, storing its API key in OpenShell.

```
mbox provider create <--anthropic-api-key|--openai-api-key|--redhat-enmaas> [--from-existing] <NAME>
```

|                       |                                                                                |
| --------------------- | ------------------------------------------------------------------------------ |
| `<NAME>`              | Name for the provider, e.g. `anthropic`                                        |
| `--anthropic-api-key` | The Anthropic API, with an API key (for Claude Code)                           |
| `--openai-api-key`    | The OpenAI API, with an API key (for Codex)                                    |
| `--redhat-enmaas`     | Red Hat EnMaas (for Claude Code and Codex)                                     |
| `--from-existing`     | Read the key from the environment instead of asking for it (see [Types](#types)) |

Exactly one type is required. Without `--from-existing`, the key is read from the terminal
without echoing it (or as a line from standard input, if that isn't a terminal).

### `provider list` {#provider-list}

List inference providers, with their types and statuses. The status is `ok`, or says that
the OpenShell provider holding the key is missing (sandboxes can't be created with the provider
then); [`provider set-credentials`](#provider-set-credentials) creates it again.

```
mbox provider list
```

### `provider set-credentials` {#provider-set-credentials}

Replace a provider's API key.

```
mbox provider set-credentials [--from-existing] <NAME>
```

|                   |                                                             |
| ----------------- | ----------------------------------------------------------- |
| `<NAME>`          | Provider name                                               |
| `--from-existing` | Read the key from the environment instead of asking for it  |

The key is read as for [`provider create`](#provider-create). If the provider's OpenShell
provider is missing, it is created again.

### `provider delete` {#provider-delete}

Delete a provider, and its key.

```
mbox provider delete <NAME>
```

|          |               |
| -------- | ------------- |
| `<NAME>` | Provider name |

The provider's OpenShell provider, which holds its key, is deleted too.

A provider can't be deleted while an agent uses it, or while a sandbox created with an agent
that uses it exists.

</div>

## Types

| Type                | Option                | Key from (`--from-existing`) | Endpoint                  | Agents             |
| ------------------- | --------------------- | ---------------------------- | ------------------------- | ------------------ |
| `anthropic-api-key` | `--anthropic-api-key` | `ANTHROPIC_API_KEY`          | `api.anthropic.com`       | Claude Code        |
| `openai-api-key`    | `--openai-api-key`    | `OPENAI_API_KEY`             | `api.openai.com`          | Codex              |
| `redhat-enmaas`     | `--redhat-enmaas`     | `ENMAAS_KEY`                 | `api.enmaas.devshift.net` | Claude Code, Codex |

## Provider names

A provider name is up to 40 lowercase letters, digits and `-`, not starting or ending with `-`.

## Credentials

A provider's key is only stored in an OpenShell provider of the same name. Its type is a
provider profile named after the provider's type, which `mbox` imports into OpenShell the
first time it is needed. `mbox` won't create a provider whose name is already used by an
OpenShell provider it didn't create.

The profile tells OpenShell which endpoint, and which programs in the sandbox, the key is
for. EnMaas takes the same key in two ways (as a bearer token for its OpenAI-style API, and
as `x-api-key` for its Anthropic API), so its OpenShell provider holds the key twice, as
`ENMAAS_KEY` and `ENMAAS_ANTHROPIC_KEY`.

## Files

`~/.config/multibox/multibox.toml`
: Providers are stored in `[providers.<name>]` tables, with a `type` key.

## See also

[Sandboxes](sandboxes.md), [Configuration](configuration.md)
