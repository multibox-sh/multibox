# DevPenguin

DevPenguin is a collection of utilities for sandboxed development.

WorkFlow

- Human writes a specification of a feature, in an GitHub issue, JIRA ticket, or simply a local markdown file
- Human creates a sandbox and runs code agent within sandbox
- Code agent reads description (from GitHub issue, JIRA ticket, or pasted in)
- Code agent produces a draft PR fixing issue
- Human tests and reviews the change _within the sandbox_. Reviews are done using tuicr.
- Code agent fixes up the change and files a PR
- **_ Security Boundary _** - the change isn't fully trusted
- Additional or the same human checks the change, approves it for CI
- CI runs
- Additional human reviews the change and merges it

Some principles here:

- Writing code is done by LLMs not humans.
- The unit of development is a Pull Request (Merge Request)
- A Pull Request should be inspired, reviewed, directed by a human.
- Development should be in sandboxes - this guards against prompt
  injection, but more importantly against supply chain attacks.

  The two commands currently provided by DevPenguin are `sbox` and
  `vbox`. This can be run as `devpenguin sbox` and `devpenguin vbox`,
  or with `eval $(devpenguin activate)` followed by `sbox` and `vbox`.

## `sbox`

```sh
sbox create (--codex  | --claude) <project>/<topic-branch-name>
# Start a new sandbox with the given project. The project
# is automatically cloned, and a branch with the given name
# created from main.
sbox create --codex linux-mcp-server/add-package-tool
# Start an auxiliary shell in the sandbox
sbox shell linux-mcp-server/add-package-tool
# Resume a sandbox that was running previously
sbox resume linux-mcp-server/add-package-tool
```

## `vm`

The `vm` subcommand manages _throwaway_ virtual machines,
that are used as development fixtures.
There are multiple backends depending on the OS -
it uses libvirt on Linux and libkbrun on MacOS.

```
vbox up # start the daemon
vbox down # stop the daemon
vbox os list # list supported operating systems
vbox create --os=<distro>:<version> [--playbook=<ansible playbook>]
vbox list
vhox ssh <name>
vbox start
vbox stop
vbox delete (--all | <name>)
```

### direct ssh support

By adding the following

```
Host *.vm.test
    User your_target_username
    ProxyCommand devpenguin vm proxy %h
```

direct ssh'ing to a vm as `ssh <name>.vm.test` is enabled.

## Mac setup

## Linux prerequisites

##

```

openshell provider profile import --file github-rw.yaml
e
podman build -t linux-mcp-server-openshell .

openshell provider create --name enmaas --type enmaas --from-existing
openshell provider create --name github-linux-mcp-server --type github-rw --from-existing

### updating credentials (say if ENMAAS_KEY changed)

```

openshell provider update --name enmaas --from-existing

```

```
