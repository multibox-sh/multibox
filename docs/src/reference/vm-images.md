# VM Images

A VM image is a named disk image that [virtual machines](virtual-machines.md) are created from,
such as `rhel-10.2` or `fedora-45`. Images are imported on the host from files you download;
sandboxes can list them and create VMs from them, but can't add them.

An image name is a stable handle: `vmimage update` points the name at a newer file
(say, a respin), and VMs created afterwards use the new file, while existing VMs keep the one
they were created from.

## Commands

<div class="cli-docs">

### `vmimage import` {#vmimage-import}

Add a new image from a downloaded RHEL KVM guest image or Fedora Cloud (Generic) image.

```
mbox vmimage import [OPTIONS] <NAME> <FILE>
```

|                                   |                                                                                                       |
| --------------------------------- | ----------------------------------------------------------------------------------------------------- |
| `<NAME>`                          | Name for the image, e.g. `rhel-10.2` or `fedora-45`                                                   |
| `<FILE>`                          | Image file, e.g. `rhel-10.2-aarch64-kvm.qcow2` or `Fedora-Cloud-Base-Generic-45-1.4.aarch64.qcow2`    |
| `-d, --description <DESCRIPTION>` | Description of the image (default: e.g. `RHEL 10.2 (aarch64)` or `Fedora 45 (aarch64)`)               |
| `--take`                          | Move the file into multibox's storage instead of copying it                                           |

An image name is made of lowercase letters, digits, `-` and `.`, starting with a letter or digit.
See [Supported images](#supported-images) for what the file can be.

### `vmimage update` {#vmimage-update}

Point an existing image at a new file.

```
mbox vmimage update [OPTIONS] <NAME> <FILE>
```

|          |                                                             |
| -------- | ----------------------------------------------------------- |
| `<NAME>` | Image name                                                  |
| `<FILE>` | The new image file                                          |
| `--take` | Move the file into multibox's storage instead of copying it |

The new file must be of the same OS as the image (RHEL or Fedora). Existing VMs are not affected.

### `vmimage list` {#vmimage-list}

List images, with their descriptions, current files, and the number of VMs created from each.

```
mbox vmimage list
```

In a sandbox, this lists the images the sandbox can create VMs from, with their OS and version.

### `vmimage delete` {#vmimage-delete}

Delete an image.

```
mbox vmimage delete <NAME>
```

|          |            |
| -------- | ---------- |
| `<NAME>` | Image name |

The image's data is kept until no VM created from it remains.

### `vmimage import-attached` {#vmimage-import-attached}

Experimental: in a VM created with `--attach-image`, import the attached images in place.

```
mbox vmimage import-attached [OPTIONS]
```

|                               |                                                                                                                                                            |
| ----------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `--credentials <CREDENTIALS>` | Where the descriptions of the attached images are: readable copies of the `mbox.image.*` files, which only root can read in the original directory (default: `/run/credentials/@system`) |

This is run inside a VM, by a multibox installed there, to use the images attached with
[`vm create --attach-image`](virtual-machines.md#experimental) without copying them.
Each image is imported under the name it has on the host. Images already imported are skipped,
so it can be run again.

</div>

## Supported images

The OS, version and architecture of an image are taken from its file name,
so files must keep the names they were downloaded with:

RHEL
: The KVM guest image from <https://access.redhat.com/downloads/content/rhel>,
named like `rhel-10.2-aarch64-kvm.qcow2`.

Fedora
: The Fedora Cloud "Generic" image from <https://fedoraproject.org/cloud/download>,
named like `Fedora-Cloud-Base-Generic-45-1.4.aarch64.qcow2` (or, for Fedora 40 and 41,
`Fedora-Cloud-Base-Generic.aarch64-41-1.4.qcow2`).

Files may be `.qcow2` or `.raw`. The image's architecture must be the host's
(`aarch64` on Apple silicon Macs).

## RHEL registration

RHEL VMs register with Red Hat at their first boot, which gives them the RHEL repositories.
They register with an [activation key](https://console.redhat.com/insights/connector/activation-keys),
set with these [configuration](configuration.md) keys:

```sh
mbox config set rhel.org_id 1234567
mbox config set rhel.activation_key myuser-mbox
```

Creating a RHEL VM fails if either is unset.

## Fedora mirrors

By default, a Fedora VM's `dnf` finds mirrors through Fedora's mirror manager, as usual.
When the `fedora.mirror` [configuration](configuration.md) key is set, Fedora VMs created
afterwards use that one mirror for the `fedora` and `updates` repositories instead
(and the `fedora-cisco-openh264` repository, which is only available through the mirror manager,
is disabled). The value is the http(s) URL of the mirror's `linux` directory,
the one containing `releases/` and `updates/`:

```sh
mbox config set fedora.mirror https://dl.fedoraproject.org/pub/fedora/linux
```

A sandbox's VMs need this, since they can't reach the mirror manager. Setting it also lets
sandboxes' VMs reach the mirror, and makes sandbox image builds use it.

## Storage

`vmimage import` checksums the file and stores it, read-only, by its SHA-256.
Importing the same file under a second name doesn't store it again.
With `--take`, the file is moved rather than copied (or, on another filesystem, copied and then removed).

For the krunkit backend, an image is converted to a raw file the first time a VM is created from it;
the raw file is kept with the image.

Image data stays as long as an image points to it or a VM was created from it.
Once nothing uses it, it is removed by the next `vm delete`, or `vmimage` command that changes images.

## Files

`~/.config/multibox/multibox.toml`
: Each image's description and OS, in `[vmimage.<name>]` tables.

`~/.local/share/multibox/images/<name>.json`
: The file that the image currently points to.

`~/.local/share/multibox/images/<sha256>/`
: The stored image file, and its raw conversion.

## See also

[Virtual Machines](virtual-machines.md), [Using Virtual Machines](../virtual-machines-intro.md),
[Configuration](configuration.md)
