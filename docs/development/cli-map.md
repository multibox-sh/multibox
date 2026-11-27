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
mbox sandbox build-image <project>

# Simple CLI for editing ~/.config/multibox/multibox.toml; not all
# edits are necessarily possible this way.
mbox config set rhel.org_id <value>
mbox config get rhel.org_id
mbox config unset rhel.org_id

# VM image config (description/os/url) is in multibox.toml; the pointer to
# the current image file is in ~/.local/share/multibox/images/<image-name>.json,
# images are in ~/.local/share/multibox/images/<sha256sum>/<basename>
# OS is autodetected from basename of URL/file if not supplied
# (URL import and non-RHEL OSes are future work)
mbox vmimage import [-d <description>] [--os=rhel] <image-name> <url>
# --take moves the image into multibox's private directory
mbox vmimage import [-d <description>] [--take] <image-name> <downloaded-image>
mbox vmimage update [--take] <image-name> <downloaded-image>
mbox vmimage update <image-name> [<url>]
mbox vmimage list
mbox vmimage delete <image-name>

# VMs
mbox vm list
mbox vm create -i <image> <slug>
mbox vm start|stop|restart|delete <slug>
mbox vm ssh-proxy <hostname> [<port>]  # hostname is <slug>.mbox.test

# The daemon that runs VMs (started on demand by 'mbox vm')
mbox daemon run [--foreground]|stop|status

# Toolboxes
mbox toolbox create [registry/image] <slug>

# Terminal integration
mbox select [--kitty/--tmux]
```
