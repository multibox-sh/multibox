# Developing multibox in a multibox sandbox

A multibox sandbox for this repository (see "multibox-in-multibox" in
[epics/](epics/multibox-in-multibox.md)) can build and unit-test multibox
directly. Anything that needs a real host (OpenShell, podman, VMs) is tested
in a **dev VM**: a Fedora VM that the sandbox creates, with nested
virtualization, where a second multibox runs.

Two different `mbox` binaries are around:

- `/usr/local/bin/mbox` is the sandbox's own VM client (`mbox vm ...`,
  talking to the multibox on the host). Use it to manage the dev VM.
- `target/debug/mbox` is the multibox you're working on. It doesn't do
  anything useful in the sandbox itself (there's no OpenShell or podman
  here); copy it into the dev VM.

## What can be tested where

- In the sandbox: everything the checks in AGENTS.md cover.
- In the dev VM (Linux, aarch64, under KVM): the daemon, OpenShell sandboxes
  (`mbox sandbox create`), image builds, VM management with the qemu backend
  on Linux, and `dev/vm-setup.sh`.
- Nowhere here: anything macOS (krunkit, `hdiutil`, the podman machine).
  Leave that for the user to try on the host, and say so.

## Creating the dev VM

The dev VM runs the `mbox` you build here, which is linked against this
sandbox's glibc, so it must be the same Fedora release as the sandbox:

```sh
. /etc/os-release
mbox vm create -i fedora-$VERSION_ID --nested --memory 8G --cpus 4 \
    --disk-size 40G --attach-image fedora-$VERSION_ID dev
```

- If there's no image `fedora-<release>`, ask the user to import the
  matching Fedora Cloud image on the host (`mbox vmimage import`).
- `--nested` gives the VM `/dev/kvm`, for the VMs the inner multibox makes.
  It fails if the host can't do nested virtualization.
- `--attach-image` attaches the same image, for the inner multibox to make
  VMs from (experimental; see `src/vm/attach.rs`).
- 8G is all of a sandbox's VM memory by default; the user can raise it with
  `mbox config set repos.multibox.sandbox_vms.max_memory_mib 16384`.
- The dev VM can only reach what this sandbox's features allow its VMs: the
  Fedora mirror, registry.fedoraproject.org, crates.io and ghcr.io, but not
  github.com.

## Setting it up

The dev VM can't download OpenShell from GitHub itself, so fetch the RPMs
here (the version should match the host's OpenShell; 0.1.4 for now):

```sh
gh release download v0.1.4 -R NVIDIA/OpenShell -D /tmp/openshell-rpms \
    -p "openshell-0.1.4-1.fc44.$(uname -m).rpm" \
    -p "openshell-gateway-0.1.4-1.fc44.$(uname -m).rpm"
rsync -a /tmp/openshell-rpms dev.mbox.test:
```

Then build, copy the sources and the binary in, and run the setup script:

```sh
cargo build
rsync -a --exclude target --exclude .git ./ dev.mbox.test:multibox/
rsync -a target/debug/mbox dev.mbox.test:multibox/target/debug/
ssh dev.mbox.test 'OPENSHELL_RPMS=~/openshell-rpms multibox/dev/vm-setup.sh'
```

`dev/vm-setup.sh` installs qemu-kvm and OpenShell, starts the OpenShell
gateway, and configures the inner multibox: it links
`~/multibox/target/debug/mbox` as `mbox` on the PATH, uses the same Fedora
mirror, and imports the attached image. It can be run again, e.g. after
recreating the VM. The sources are copied too because the inner multibox
builds the sandbox client from them.

## The loop

```sh
cargo build
rsync -a --exclude target --exclude .git ./ dev.mbox.test:multibox/
rsync -a target/debug/mbox dev.mbox.test:multibox/target/debug/
ssh dev.mbox.test 'mbox daemon stop; mbox daemon run'
```

Then run things in the dev VM over ssh, e.g. a minimal inner sandbox (no
repository, no agent, no default features):

```sh
ssh -t dev.mbox.test mbox sandbox create --no-repo --no-default-features --bare t1
```

The dev VM keeps its disk while this sandbox exists, even if the sandbox is
stopped; VMs are only deleted with the sandbox.

## Inner VMs

The inner multibox makes VMs with the qemu backend. qemu VMs on Linux are
what attached-vms.md step 5 adds ("qemu VMs are only supported on macOS for
now" until then). What's known about running them nested on this hardware
(see R1 in [the plan](epics/multibox-in-multibox.md)):

- On aarch64, qemu needs `-M virt,gic-version=3,its=off`: with the default
  GICv2 the guest stalls immediately, and with the ITS the guest hangs once
  it probes PCI devices.
- Fedora's `/usr/share/edk2/aarch64/QEMU_EFI.fd` is a debug build that
  floods the serial console and boots slowly; `QEMU_EFI.silent.fd` is next
  to it.
- The attached image is `/dev/vdb` (krunkit) in the dev VM, holding the
  image's qcow2 file; the inner multibox uses it as a qcow2 backing file.
