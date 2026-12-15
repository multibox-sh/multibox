# Getting Started

After [installing](installation.md) the prerequisites and MultiBox, first setup a coding agent.

```sh
mbox agent create --claude-code claude
```

Or:

```sh
mbox agent create --codex codex
```

Since no inference provider is given, you'll have to log into your Claude or ChatGPT subscription
for each sandbox. If you have an API key (or corporate inference proxy), you can set up an
inference provider so that logging in is not necessary.

```sh
# Uses ANTHROPIC_API_KEY from the environment
mbox provider create --anthropic-api-key anthropic --from-existing
mbox agent create --claude-code --provider anthropic claude-api
```

Then add an initial repository and create a sandbox for it:

```sh
mbox repo add multibox-sample https://github.com/multibox-sh/multibox-sample \
    --feature tool:uv \
    --prefix=sample
mbox sandbox create -a claude -r multibox-sample first-recipe
```

- `--feature=tool:uv` - the sandbox will contain the `uv` Python environment management tool and get read-only access to `pypi.org`
- `--prefix=sample` - openshell sandboxes will be named as `sample-first-recipe`. Since OpenShell
  sandboxes have strict limits on name length, the full repository name can't be used.

If you don't already have a fork of the `multibox-sample` repository,
you will be prompted if you want to create one.
If you skip this, you'll need a fork before you can open a pull request on GitHub.
The sample repository closes pull requests automatically.

After logging into Claude and going through the setup questions, prompt the agent to make a change:

```
> Please add a recipe for tomato soup to the recipe file and commit the result
```

In another terminal run:

```
mbox connect --shell sample-first-recipe
```

and run:

```
tuicr
```

to examine the changes. When you're ready, ask Claude to queue a
**pull request proposal** for review on the host.

```
> Please queue a proposal for the tomato soup recipe.
```

On the host, review the proposal and file it when you're happy with it.

```sh
mbox pr review first-recipe.sample-first-recipe
mbox pr file first-recipe.sample-first-recipe
```

Choosing **File** opens a pull request on GitHub using your host `gh` login.
