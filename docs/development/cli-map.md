This is a rough map of what the CLI would look like with all anticipated additions.

```sh
# Repositories
mbox repo add <github-url>

# Agents
mbox agent add [--claude/--codex/--openshell] --endpoint enmaas
mbox agent list

# Boxes (works across all types)
mbox list
mbox connect [--agent/--shell] <slug>

# Sandboxes
mbox sandbox create [-i/--interactive] -r <repo> -a <agent> <slug>

# VMs
mbox vm create -i <image> <slug>
mbox vm ssh-proxy <hostname>  # hostname is <slug>.mbox.test

# Toolboxes
mbox toolbox create [registry/image] <slug>

# Terminal integration
mbox select [--kitty/--tmux]
```
