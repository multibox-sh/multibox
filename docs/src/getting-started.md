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
If you say no, then PR creation will fail unless you create one manually.
That's fine here, though feel free to create a fork and a PR - PRs will be closed automatically.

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

to examine the changes. Assuming you are happy with the result, ask Claude to file a PR.

```
> Please file a PR for the recipe
```

MultiBox will use the `gh` client outside the sandbox to file a PR with the changes.
