# Agents and inference providers

Issue: #31

Today the agent is a flag on `sandbox create` (`--claude`, `--codex`,
`--bare`), and inference is hard-wired to Red Hat EnMaas: every sandbox
with an agent gets an OpenShell provider named `enmaas`, which the user has
to create by hand (with a profile from `providers/enmaas.yaml` and an
undocumented two-credential trick), and the entrypoint configures both
agents for EnMaas's endpoints. Nobody outside Red Hat can use that.

This epic makes agents and inference providers named objects that `mbox`
manages, the way it already manages repositories and their GitHub
providers:

```sh
mbox agent create --claude-code claude              # Claude subscription, logged in per sandbox
mbox agent create --codex codex                     # ChatGPT subscription, logged in per sandbox
mbox provider create --anthropic-api-key anthropic --from-existing   # ANTHROPIC_API_KEY
mbox agent create --claude-code --provider anthropic claude-api
mbox sandbox create -a claude -r multibox-sample first-recipe
```

## Scope

At the end:

- **Providers** (`mbox provider create|list|set-credentials|delete`) are
  kept in `[providers.<name>]` in multibox.toml, holding their type. The
  key itself is only in an OpenShell provider of the same name, created
  with a profile that `mbox` imports as needed (like `github-rw`). Types:

  | Option                | Credential             | Endpoint                    | Agents           |
  | --------------------- | ---------------------- | --------------------------- | ---------------- |
  | `--anthropic-api-key` | `ANTHROPIC_API_KEY`    | `api.anthropic.com`         | Claude Code      |
  | `--openai-api-key`    | `OPENAI_API_KEY`       | `api.openai.com`            | Codex            |
  | `--redhat-enmaas`     | `ENMAAS_KEY`           | `api.enmaas.devshift.net`   | Claude Code, Codex |

  `create` asks for the key on the terminal (no echo, as `repo
  set-credentials` does), or with `--from-existing` reads it from the
  environment variable in the table. For EnMaas, `mbox` stores the one key
  as both of the profile's credentials, so the by-hand step goes away.

- **Agents** (`mbox agent create|list|delete`) are kept in
  `[agents.<name>]`, holding the agent type (`claude-code` or `codex`)
  and optionally a provider. `create` refuses a provider whose type
  doesn't work with the agent type (e.g. Codex with an Anthropic key).
  More settings (model, extra arguments, instructions from #36) can be
  added as keys later.

- **An agent without a provider** uses the agent's own login (a Claude or
  ChatGPT subscription): the agent asks for it the first time it starts
  in each sandbox, and the login stays in that sandbox.

- **`sandbox create`** takes the agent and the repository as options, and
  both are required, so a sandbox without one is never made by mistake:

  ```
  mbox sandbox create (-a <agent> | --no-agent) (-r <repo> | --no-repo) [OPTIONS] <task>
  ```

  `-a`/`-r` are short for `--agent`/`--repo`. `--bare` becomes
  `--no-agent`. `--no-repo` stays a flag rather than `--repo=none`, so
  that `--repo` could later be repeatable (#28). The task (or, with
  `--no-repo`, the sandbox's name) is the positional argument, instead of
  `<repo>/<task>`. `sandbox build-image` takes the same `-a`/`--no-agent`
  and `-r`/`--no-repo`. The `-i` form and `mbox select`'s create form
  choose among the configured agents (and "no agent") instead of the
  three fixed clients.

- **The sandbox** gets its agent's provider (if any) instead of `enmaas`.
  The entrypoint configures the agent from two environment variables:
  the agent type and the provider type. Nothing EnMaas-specific is left
  outside the `redhat-enmaas` case.

- Images stay per agent *type*, not per agent: `mbox-<repo>-<type>`
  (`claude-code`, `codex`, or `none` for `--no-agent`), since the provider
  doesn't change what's installed. The `agent:` features are renamed to
  match (`agent:claude-code`, `agent:codex`).

- Documentation: new reference chapters for agents and providers,
  `sandboxes.md` and `repository-features.md` updated, and Getting
  Started checked against what was built.

Out of scope: per-repository default agents, choosing models, other
inference services (Bedrock, Vertex, local models), and carrying a
subscription login from one sandbox to the next.

## Research findings

- `src/sandbox.rs` (`create_argv`) adds `--provider enmaas` for any
  client except bare. `containers/sandbox/entrypoint.sh` hard-codes EnMaas
  three times: `wait_for_inference` polls its `/v1/models`, Codex gets a
  `config.toml` with an `enmaas` model provider, and Claude Code gets
  `ANTHROPIC_BASE_URL` and an `ANTHROPIC_API_KEY` copied from
  `ENMAAS_ANTHROPIC_KEY`. The comment says `wait_for_inference` has never
  actually had to wait.
- OpenShell only puts a provider's credential where its profile's
  `auth_style` says. EnMaas takes the same key as a bearer token (OpenAI
  style) and as `x-api-key` (Anthropic), so `providers/enmaas.yaml` has
  two credentials from two variables with the same value.
- `providers/codex-api.yaml` (an OpenAI API key for Codex) is in the
  tree but unused. There's no Anthropic API key profile yet.
- Network policy for agents comes from two places. The provider's profile
  allows its endpoints for its listed binaries. The `agent:claude`
  feature allows `api.anthropic.com`, `platform.claude.com`, statsig,
  sentry and `raw.githubusercontent.com` for the claude binary. The
  `agent:codex` feature has no policy at all, because everything Codex
  needed came from the `enmaas` provider. A Codex subscription login
  needs hosts that nothing allows yet.
- `Client` (`src/project.rs`) is used for the CLI flags, image names,
  `SBOX_CLIENT`, the form's radio buttons, `select`'s create command, and
  `repo delete`'s image cleanup (`Client::ALL`). An agent type replaces it
  in each of those places.
- `repo.rs` already has what providers need: `read_token`,
  `provider_exists`, profile import (`ensure_profile`), and creating or
  updating an OpenShell provider with the secret passed in the
  environment. These can move to a shared module (e.g. `src/provider.rs`)
  and be used for both.
- Testing inference end to end needs real keys and subscriptions. The dev
  VM can't reach the inference endpoints (its VM egress doesn't allow
  them, and shouldn't), so the last check of each provider type runs on
  the host, by a maintainer.

Not yet verified when planning, and found out during the work:

- OpenShell (0.1.11) has no built-in provider profiles, so `mbox` ships
  all three.
- Claude Code with an Anthropic key in its environment worked on the host
  with nothing set up ahead of time.
- The logins' browser steps happen on the host. In the sandbox, Claude
  Code needs `platform.claude.com` (token exchange and refresh), which it
  turned out to use with every provider type too. Codex logs in with a
  device code (`codex login --device-auth`) against `auth.openai.com`, and
  a ChatGPT login sends requests to `chatgpt.com` instead of
  `api.openai.com`.

## Open questions and decisions

- Q1. **An agent is a type and an optional provider.** Nothing else for
  now.
- Q2. **Provider types: Anthropic API key, OpenAI API key, Red Hat
  EnMaas.** The OpenAI key gives Codex an option that isn't a
  subscription. It uses the existing `codex-api.yaml`, renamed.
- Q3. **`sandbox create` requires `-a <agent>` or `--no-agent`, and
  `-r <repo>` or `--no-repo`.** The task is positional.
- Q4. **OpenShell providers have the same name as the `mbox` provider**,
  with no prefix (so `openshell provider list` shows `anthropic`).
  `mbox` refuses to create a provider over an existing OpenShell provider
  that it doesn't know about. Collisions (e.g. with a repository's
  `github-<repo>`) are dealt with if they turn out to matter.
- Q5. **Subscription logins are allowed, though the token is in the
  sandbox.** The agent (or anything it runs) can read the long-lived
  login token and send it anywhere the policy allows, unlike a provider
  key, which never enters the sandbox. There's no way around that without
  a lot of complexity, most of the sandbox's value remains, and using
  mbox with a subscription is important. The policy only opens the login
  hosts to the agent's own binary, and the documentation says what's
  exposed.
- Q6. **No `agent set` for now.** `delete` and `create` again, since an
  agent is two settings.
- Q7. **Agents and providers in use can't be deleted.** `agent delete`
  refuses while a sandbox uses the agent, and `provider delete` refuses
  while an agent or a sandbox uses the provider, naming them. Otherwise
  either a sandbox goes on using a credential the user thinks is deleted,
  or it stops working. To know which sandboxes use what, the sandbox's
  registration (`src/daemon/registry.rs`, which already records its
  repository) also records its agent and provider. Only registrations
  of sandboxes that still exist in OpenShell count. Deleting a provider
  deletes its OpenShell provider too.
- Q8. **`wait_for_inference` is dropped**, in its own commit at the start
  of the work. It's never been seen to wait and it only knows EnMaas. It
  can be brought back if the problem comes back.

## Plan of work

### Step 1 - Inference providers

_Filed as PR #44_

First, a commit dropping `wait_for_inference` from the entrypoint (Q8).

`mbox provider create|list|set-credentials|delete`, `[providers.<name>]`
in the configuration, and profiles for the three types (Anthropic key
new, `codex-api.yaml` renamed to `openai-api-key.yaml`, `enmaas.yaml`).
`repo.rs`'s token and OpenShell-provider helpers move to a shared module
first (a separate restructuring commit). Reference documentation for
`mbox provider`.

Nothing uses the providers yet: sandboxes still get `enmaas`. So
`provider delete` doesn't check for users until step 2.

### Step 2 - Agents, and choosing them in `sandbox create`

_Filed as PR #46_

- `mbox agent create|list|delete` and `[agents.<name>]`. Until step 3,
  `agent create` requires `--provider`.
- `Client` becomes an agent type (`claude-code`, `codex`). Image names,
  `agent:` feature names and `repo delete`'s image cleanup follow.
- `sandbox create` and `build-image` take `-a`/`--no-agent` and
  `-r`/`--no-repo` with the task as the argument. The `-i` form, `select`
  and `launch_create_window` are updated to match.
- `create_argv` adds the agent's provider instead of `enmaas`, and passes
  the agent type and provider type (replacing `SBOX_CLIENT`).
- Sandbox registrations record the agent and provider. `agent delete`
  and `provider delete` refuse while they're in use (Q7).
- The entrypoint configures each agent for each provider type it
  supports: the EnMaas setup moves into the `redhat-enmaas` cases, and the
  Anthropic and OpenAI key cases are added.
- Reference documentation for `mbox agent` and the new `sandbox create`.
  Getting Started is checked against it.

Tested in the dev VM up to the agent starting (with a dummy key), and on
the host with real keys for each provider type.

**Update**: the dev VM can't install the agents (their installers aren't in
its VM egress, see #50), so it only tested sandboxes without an agent, and
the in-use checks against a registration edited by hand. The agents were
tested on the host. The entrypoint's cases got tests of their own, run
with stub agents, in #55.

### Step 3 - Subscription logins

_Filed as PR #47_

Agents without a provider. Each agent type gets the policy for its login
hosts, added only to sandboxes whose agent has no provider (so a sandbox
with an API key doesn't get them). The entrypoint starts the agent
without inference settings, so that it asks for a login. `agent create`
no longer requires `--provider`. Documentation describes the login, and
the exposure from Q5.

Tested on the host with a Claude and a ChatGPT subscription.

**Update**: only Codex needed login policy (`auth.openai.com`,
`chatgpt.com`); Claude Code's login uses `platform.claude.com`, which
`agent:claude-code` allows for every provider type. The entrypoint logs
Codex in with `codex login --device-auth`, since its usual login waits
for the browser at localhost.

### Follow-ups

Testing on the host turned up three problems with Codex, which predated
this work, fixed in PR #57: `/var/tmp` wasn't writable (SQLite needs it), the
profiles didn't allow the installer's real binary under
`/usr/local/lib/codex` (`/usr/local/bin/codex` links to it), and Codex
sent its requests from a daemon it downloads into `~/.codex`, now turned
off with `--no-daemon`.

mbox only imports a provider profile that OpenShell doesn't have, so a
changed profile has to be updated by hand (#58).
