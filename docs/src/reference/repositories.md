# Repositories

A repository represents a remote Git repository. After making changes in a
checkout, you can submit them upstream as a pull request on GitHub. GitLab
calls its equivalent a merge request.

When configuring a repository, we provide the GitHub/GitLab/etc. URL for the repository,
and also describe what capabilities a sandbox needs to work on the repository -
the [_features_](repository-features.md) that the sandbox container should have.

## Commands

<div class="cli-docs">

### `repo add` {#repo-add}

Add a repository, and set its GitHub token (unless `--no-credentials`).

```
mbox repo add [OPTIONS] <NAME> <URL>
```

|                       |                                                                                                                      |
| --------------------- | -------------------------------------------------------------------------------------------------------------------- |
| `<NAME>`              | Name for the repository, e.g. `linux-mcp-server`                                                                     |
| `<URL>`               | Its GitHub URL, e.g. `https://github.com/rhel-lightspeed/linux-mcp-server.git`                                       |
| `--prefix <PREFIX>`   | Prefix for its sandboxes' names, `<prefix>-<task>` (default: the name; see [Sandbox names](#sandbox-names))          |
| `--feature <FEATURE>` | A feature its sandboxes get (see [`mbox feature list`](repository-features.md#feature-list); repeatable)             |
| `--no-credentials`    | Don't ask for a GitHub token now; set it later with [`repo set-credentials`](#repo-set-credentials)                  |

Unless `--no-credentials` is given, `repo add` then asks for the repository's GitHub token,
as [`repo set-credentials`](#repo-set-credentials) does.

### `repo list` {#repo-list}

List repositories, with their prefixes, URLs and features.

```
mbox repo list
```

### `repo set-features` {#repo-set-features}

Replace a repository's features.

```
mbox repo set-features <NAME> [FEATURES]...
```

|              |                                                                              |
| ------------ | ---------------------------------------------------------------------------- |
| `<NAME>`     | Repository name                                                              |
| `[FEATURES]` | The new features (see [`mbox feature list`](repository-features.md#feature-list)); none to clear them |

The new features apply to sandboxes created afterwards; existing sandboxes keep their image and policy.

### `repo set-credentials` {#repo-set-credentials}

Set the GitHub token that the repository's sandboxes get.

```
mbox repo set-credentials <NAME>
```

|          |                 |
| -------- | --------------- |
| `<NAME>` | Repository name |

The token is read from the terminal without echoing it (or as a line from standard input,
if that isn't a terminal). See [Credentials](#credentials).

### `repo delete` {#repo-delete}

Delete a repository and its sandbox images.

```
mbox repo delete <NAME>
```

|          |                 |
| -------- | --------------- |
| `<NAME>` | Repository name |

Existing sandboxes for the repository are not affected. The repository's OpenShell provider,
which holds its token, is kept for them; remove it with `openshell provider delete github-<name>`.

</div>

## Repository names and URLs

A repository name is up to 40 lowercase letters, digits and `-`, not starting or ending with `-`.

Only GitHub repositories, accessed over HTTPS, are supported:
the URL must have the form `https://github.com/<owner>/<repo>` (optionally ending in `.git`).

## Sandbox names

A repository's sandboxes are named `<prefix>-<task>`. OpenShell limits sandbox names to
19 characters, so the prefix must leave room for a task name of at least 6 characters,
and a repository with a long name needs a shorter `--prefix`. The prefix follows the same rules as
the name, and each repository must have a different prefix.

## Credentials

A repository's GitHub token is only stored in an OpenShell provider, named `github-<name>`,
which each of its sandboxes gets. The provider has the type `github-rw`, a provider profile
that `mbox` imports into OpenShell the first time it is needed.

Use a [fine-grained personal access token](https://github.com/settings/personal-access-tokens)
for only that repository, with _Contents_ and _Pull requests_ read/write permissions:
the sandbox can use the token for anything on github.com that it allows.

Within the sandbox, the token is used by `git` (via `gh auth setup-git`) and `gh`.

## Files

`~/.config/multibox/multibox.toml`
: Repositories are stored in `[repos.<name>]` tables, with `url`, `prefix` and `features` keys.
A repository can also override the [limits on its sandboxes' VMs](virtual-machines.md#sandbox-vm-limits)
in `[repos.<name>.sandbox_vms]`.

## See also

[Repository Features](repository-features.md), [Sandboxes](sandboxes.md), [Configuration](configuration.md)
