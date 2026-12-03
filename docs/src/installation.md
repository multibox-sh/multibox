# Installation

## Prerequisites - Linux

### General

MultiBox is developed and tested on Fedora; the package names below are Fedora's.
You'll need Git (with `user.name` and `user.email` configured) and podman:

```sh
sudo dnf install git podman
```

### OpenShell

Follow the instructions from the [OpenShell documentation](https://docs.nvidia.com/openshell/about/installation).

### Virtual machines

VMs on Linux use qemu with KVM (your user must be able to open `/dev/kvm`), and gvproxy:

```sh
# aarch64
sudo dnf install qemu-system-aarch64-core qemu-img gvisor-tap-vsock xorriso
# x86_64 (untested)
sudo dnf install qemu-system-x86-core edk2-ovmf qemu-img gvisor-tap-vsock xorriso
```

## Prerequisites - macOS

VMs require a Mac with Apple silicon, running macOS 14 or later.

### podman

Install the macOS package from https://github.com/podman-container-tools/podman/releases,
then start the Linux virtual machine where containers will run:

```
podman machine init
podman machine start
```

The podman package also includes `krunkit` and `gvproxy` (in `/opt/podman/bin`), which MultiBox uses to run VMs.
VMs also need `qemu-img`, from [Homebrew](https://brew.sh):

```sh
brew install qemu
```

### OpenShell

Follow the instructions from the [OpenShell documentation](https://docs.nvidia.com/openshell/about/installation).
Note that OpenShell is installed using HomeBrew, but _not_ from the standard homebrew repositories.
To update to a newer version OpenShell, run the installer again, rather than trying to update through `brew`.

After installing OpenShell, configure it to use the podman provider - in `~/.config/openshell/gateway.toml`
add:

```toml
[openshell.gateway]
compute_driver = "podman"
```

To check that the openshell client can reach the gateway correctly, run `openshell status`.

## Installing MultiBox

```sh
curl -LsSf https://multibox.sh/install.sh | sh
```

This simply downloads the latest release from [GitHub](https://github.com/multibox-sh/multibox/releases)
and installs it your home directory. You can do that manually as well.

## Installing from source

To install MultiBox from source, you'll need Git and [Rust](https://rustup.rs/) installed.

```sh
git clone https://github.com/multibox-sh/multibox
cd multibox
cargo install --path .
```

This installs `mbox` into `~/.cargo/bin`.
