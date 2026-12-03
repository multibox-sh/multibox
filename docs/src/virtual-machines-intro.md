# Using Virtual Machines

A sandbox gives you or your agent restricted user-level access inside a Linux container.
This is not sufficient for all development tasks. Some examples:

- Testing code that manages system level configuration
- Building new operating system packages and installing them
- Building and running containers

MultiBox's Virtual Machine support expands agent capabilities by allowing agents to start
and control virtual machines.

We don't want these virtual machines to be a route to bypassing the sandbox network
policy, so network traffic is redirected through a `gvproxy` process running
in the sandbox. When creating a repository definition, you can provide features
like `vm-egress:crates.io` to allow particular types of network egress.
By default, no egress is allowed, though the VM will be able to access
services running on `localhost` within the sandbox.

![Network flow for a VM attached to a sandbox](images/vm-network-flow.svg)

Virtual machines can also be started and controlled directly from the host.

## Creating a vmimage

Virtual machines are created from "VM Images". For example, to create
a Fedora virtual machine, you first need to download and import the image.

```sh
mbox vmimage import --take fedora-45 ~/Downloads/Fedora-Cloud-Base-Generic-45-1.4.aarch64.qcow2
# This is the master download server - use a mirror local to your country
mbox config set fedora.mirror https://dl.fedoraproject.org/pub/fedora/linux
```

> [!NOTE]
> The fedora.mirror configuration is optional in general, but necessary to successfully use the vmimage from within a sandbox, since otherwise packages will be downloaded from a dynamic mirror. Add the `vm-egress:fedora-mirror` feature to your sandbox repository definition to allow downloading from the configured mirror.

## Creating a VM and ssh'ing to it

Once you've created a VM image, creating a VM is as simple as:

```sh
mbox vm create -i fedora-45 my-fedora
```

`mbox vm` has additional subcommands for managing VMs: `list`, `start`,
`stop`, `restart`, `delete`.

To connect to VMs by name, add this to `~/.ssh/config`:

```
Host *.mbox.test
    User mbox
    ProxyCommand mbox vm ssh-proxy %h %p
    StrictHostKeyChecking no
    UserKnownHostsFile /dev/null
    LogLevel ERROR
```

then connecting to a VM is as simple as:

```
ssh my-fedora.mbox.test
```

## Attaching VMs to sandboxes

VM Images must be defined on the host as above, then sandboxes can create and manage
virtual machines as above. Sandboxes can only see and manage VMs that they
have created themselves. Code agents running within a sandbox automatically receive
instructions about using VMs as standing instructions.

MultiBox uses a daemon to be the parent of its virtual machine processes and to communicate with sandboxes.
It is started as needed when running `mbox` commands from the host, but you may need to start
it manually when using VMs from a sandbox using `mbox daemon run`.
