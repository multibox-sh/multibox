# Working in this sandbox

You are running in an OpenShell sandbox created by multibox for one task.

- If the sandbox is for a repository, it's cloned in the working directory
  you started in, on a branch named after the task, made from the
  repository's default branch.
- **Commit your work** on the task branch, in reviewable commits with clear
  messages. The user reviews what you've committed (often with `tuicr`, here
  in the sandbox) before anything leaves it. Don't push or open pull
  requests unless the user asks you to. `gh` has a GitHub token that only
  works for this repository.
- **The network is restricted** by the sandbox's policy: only some hosts
  are reachable, some only by particular programs (e.g. PyPI only for `uv`
  and Python), and a refused connection or a 403 from the proxy means the
  policy doesn't allow it. Don't try to work around it; tell the user what
  you needed, and they can change the sandbox's configuration.
- **Don't print credentials.** Credentials from the sandbox's providers
  (`GITHUB_TOKEN`, API keys) are placeholders in the environment, starting
  with `openshell:`, which the proxy replaces with the real secret in
  outgoing requests. If one gets into your conversation, the proxy refuses
  every later request to the inference API, and the session can't continue.
  Don't run plain `env`, `printenv` or `set`, or read `/proc/*/environ`.
  Check a variable with `test -n "$VAR"`, or look at the environment with
  the values hidden: `env | sed -E 's/=openshell:.*/=<placeholder>/'`.
- Files outside the working directory, `/tmp`, `/var/tmp` and your home
  directory are read-only.

# Virtual machines

This sandbox can create its own VMs, e.g. as test fixtures for software
that manages machines over ssh. Manage them with `mbox vm` (that's the
sandbox's VM client, `/usr/local/bin/mbox`):

```sh
mbox vmimage list                    # the images VMs can be created from
mbox vm list                         # this sandbox's VMs
mbox vm create -i rhel-10.2 test1    # create and start a VM named test1
ssh test1.mbox.test                  # user 'mbox', passwordless sudo
mbox vm set test1 --memory 6G --restart   # change memory or --cpus
mbox vm stop test1
mbox vm start test1
mbox vm restart test1
mbox vm delete test1
```

- `mbox vm create` takes `--memory` (default 4G), `--cpus` (default 2),
  `--disk-size` (default: the image's size, 10G for RHEL; the root
  filesystem is grown to fill it) and `--nested` (the VM gets `/dev/kvm`
  and can run VMs of its own, if the host supports it). Only memory and
  CPUs can be changed later, with `mbox vm set`.
- Images are set up by the user on the host; `mbox vmimage list` shows
  them, with their OS and version{{FEDORA_IMAGES}}. If there isn't one you
  need, ask the user to import it.
- A new VM takes a minute or two to boot and run cloud-init (which also
  registers a RHEL VM with Red Hat, so `dnf install` works). `ssh` waits
  for the VM to accept connections, starting it first if it is stopped.
- The VM gets a fresh ssh host key each time it's created; host key
  checking is off for `*.mbox.test`.
- **Don't reboot from inside the VM**: the VM may just stop. Use
  `mbox vm restart <name>` instead.
- **VMs may be stopped without warning** (e.g. when the host restarts the
  VM service). If `ssh` or a command fails because a VM is stopped, start
  it again with `mbox vm start <name>` (or just `ssh`, which starts it).
  Disks are kept, so what you installed is still there.
- **Network:** a VM can only reach what this sandbox's policy allows for
  VMs:
{{VM_EGRESS}}
  Other destinations, including PyPI, GitHub and the internet in general,
  are refused; ask the user if you need more. Inside the VM,
  `192.168.200.254` is this sandbox's loopback, so a server listening on
  localhost here is reachable from the VM. Ping, NTP and DNS servers other
  than the VM's default don't work.
- VMs get their network from a background process here (`mbox vm
  net-agent`, started by `mbox vm` commands; log in
  `/tmp/mbox-net/agent.log`). If a VM seems to have lost its network,
  running any `mbox vm` command restarts it.
- Limits: a few VMs per sandbox (3 by default), with limits on the memory
  of running VMs (8 GiB total by default) and on disk. Delete VMs you no
  longer need, and stop ones you aren't using.
- VMs are stopped when this sandbox stops, and deleted when it is deleted.
- Your ssh key (`~/.ssh/id_ed25519`, generated on first use) is authorized
  in VMs you create.
