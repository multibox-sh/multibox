# Developing multibox in a multibox sandbox

A multibox sandbox for this repository can build and unit-test multibox
directly. Anything that needs a real host (OpenShell, podman, VMs) is tested
in a **dev VM**: a Fedora VM that the sandbox creates, with nested
virtualization, where a second multibox runs.

Two different `mbox` binaries are around:

- `/usr/local/bin/mbox` is the sandbox's own client (`mbox vm ...`,
  `mbox vmimage list`), talking to the multibox on the host. Use it to
  manage the dev VM.
- `target/debug/mbox` is the multibox you're working on. It can't do much
  in the sandbox itself (there's no OpenShell or podman here); copy it into
  the dev VM.

## What can be tested where

- In the sandbox: the checks in AGENTS.md.
- In the dev VM (Linux, the host's architecture, under KVM): the daemon,
  OpenShell sandboxes and their image builds, VMs with the qemu backend,
  and `dev/vm-setup.sh`.
- Nowhere here: what only runs on the host itself, such as the macOS
  backends (krunkit, `hdiutil`, the podman machine) when the host is a
  Mac. Leave that for the user to try, and say so.

## Creating the dev VM

The dev VM runs the `mbox` you build here, which is linked against this
sandbox's libraries, so it must be the same Fedora release as the sandbox.
Find the Fedora image with the sandbox's version:

```sh
. /etc/os-release; echo $VERSION_ID
mbox vmimage list
```

If there isn't one, ask the user to import the matching Fedora Cloud image
on the host. Then, with that image as `<image>`:

```sh
mbox vm create -i <image> --nested --memory 8G --cpus 4 --disk-size 40G \
    --attach-image <image> dev
```

- `--nested` gives the VM `/dev/kvm`, for the VMs the inner multibox makes.
  It fails if the host can't do nested virtualization (on a Mac, that
  needs an M3 or later and macOS 15 or later; on Linux, KVM's nesting
  enabled).
- `--attach-image` attaches the same image, for the inner multibox to make
  its VMs from (experimental; see `src/vm/attach.rs`).
- 8G is all of a sandbox's VM memory by default; the user can raise this
  repository's limit, e.g. with
  `mbox config set repos.multibox.sandbox_vms.max_memory_mib 16384`.
- The dev VM can only reach what this sandbox's policy allows its VMs (the
  "Network" part of your instructions lists it): the Fedora mirror, the
  Fedora registry, crates.io and OpenShell's images, but not github.com.

The dev VM keeps its disk while this sandbox exists, even if the sandbox is
stopped; VMs are only deleted with the sandbox.

## Setting it up

The dev VM can't download OpenShell from GitHub itself, so fetch the latest
release's RPMs here, and copy them in:

```sh
gh release download -R ai-openshell/openshell -D /tmp/openshell-rpms \
    -p "openshell-[0-9]*.$(uname -m).rpm" \
    -p "openshell-gateway-[0-9]*.$(uname -m).rpm"
rsync -a /tmp/openshell-rpms dev.mbox.test:
```

Then build, copy the sources and the binary in, and run the setup script:

```sh
cargo build
rsync -a --exclude target --exclude .git ./ dev.mbox.test:multibox/
rsync -a --mkpath target/debug/mbox dev.mbox.test:multibox/target/debug/
ssh dev.mbox.test 'OPENSHELL_RPMS=~/openshell-rpms multibox/dev/vm-setup.sh'
```

`dev/vm-setup.sh` installs qemu-kvm and OpenShell, starts the OpenShell
gateway, and configures the inner multibox: it links
`~/multibox/target/debug/mbox` as `mbox` on the PATH, uses the same Fedora
mirror, and imports the attached image. It can be run again, e.g. after
recreating the VM. The sources go in too because the inner multibox builds
the sandbox client from them.

## The loop

After a change:

```sh
cargo build
rsync -a --exclude target --exclude .git ./ dev.mbox.test:multibox/
rsync -a --mkpath target/debug/mbox dev.mbox.test:multibox/target/debug/
ssh dev.mbox.test 'mbox daemon stop; mbox daemon run'
```

Then try things in the dev VM over ssh. A minimal inner sandbox (no
repository, no agent, no default features) is quick to build and enough to
exercise most of multibox. Without a terminal (as an agent), create it with
`--detach`, and run commands in it with `openshell sandbox exec`:

```sh
ssh dev.mbox.test mbox sandbox create --no-repo --no-default-features --no-agent --detach t1
ssh dev.mbox.test 'openshell sandbox exec t1 -- bash -lc "mbox vm list"'
```

From inside it, `mbox vm create -i <image> --memory 2G v1` makes an inner VM
(with the qemu backend, from the attached image). multibox leaves its host
4G, so in an 8G dev VM an inner VM can have at most about 3.7G, and the
4G default is refused. Inner VMs are nested a level deeper, but with KVM
they still boot in about 15 s.

The image without an agent or repository (`mbox-none-none`) is minimal (no
`pkill`, for one). `openshell sandbox delete t1` deletes the sandbox, and its
VMs within a minute.

Inner sandboxes get credential placeholders too, from the inner OpenShell's
providers, and the outer proxy refuses requests containing them just the
same: don't print them (see "Don't print credentials" in your
instructions). To check which variables an inner sandbox got, look at the
names only:

```sh
ssh dev.mbox.test 'openshell sandbox exec t1 -- bash -lc "env | cut -d= -f1"'
```

The inner multibox's sandboxes and VMs can only reach what the dev VM can,
so anything they need has to be allowed at both levels (the Fedora mirror
is, for inner Fedora VMs).
