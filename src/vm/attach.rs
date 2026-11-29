//! Experimental: images attached to a VM as extra disks (`vm create
//! --attach-image`), for running multibox inside a VM
//! (docs/development/epics/multibox-in-multibox.md). Kept to this module
//! and a few hooks, so that it can be taken out again.
//!
//! The guest sees each attached image as a block device holding the bytes
//! of the image file (a qcow2 file, typically), so the guest can use it as
//! a qcow2 backing file, and its sha256 is the image's. The host describes
//! each one with an SMBIOS type 11 string, which systemd in the guest turns
//! into a system credential (`/run/credentials/@system/mbox.image.<n>`):
//!
//! ```text
//! io.systemd.credential:mbox.image.0=device=/dev/vdb name=fedora-45 sha256=... file=Fedora-....qcow2
//! ```
//!
//! `mbox vmimage import-attached`, run in the guest, imports them in place
//! (see [`crate::vmimage::import_attached`]).
//!
//! - krunkit: devices are named in command-line order, so the attached
//!   images come right after the root disk (`vdb`, `vdc`...) and before the
//!   cloud-init ISO, which is only there at first boot. krunkit can't
//!   attach a disk read-only, so each VM gets an APFS clone of the image
//!   file (`attached-<n>.img`); writes land there, never in the store.
//! - qemu: device order doesn't follow the command line, but serials can
//!   be set, so the device is given as `/dev/disk/by-id/virtio-mbox-image-<n>`.
//!   The image file is attached read-only, directly from the store.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use super::{Backend, VmRecord};
use crate::paths::Dirs;
use crate::vmimage::{self, ImageFile};

/// How many images a VM can have attached (krunkit names them `vdb`...).
pub const MAX_ATTACHED: usize = 4;
/// The prefix of each attached image's credential name.
pub const CREDENTIAL_PREFIX: &str = "mbox.image.";

/// An image attached to a VM, recorded in its `vm.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attached {
    pub name: String,
    pub image: ImageFile,
}

/// An attached image as the backend attaches it.
pub struct Disk {
    /// The file on the host.
    pub path: PathBuf,
    /// The virtio serial to set (qemu).
    pub serial: Option<String>,
    /// The SMBIOS type 11 string describing it to the guest.
    pub oem_string: String,
}

/// Look up images to attach to a new VM.
pub fn resolve(dirs: &Dirs, names: &[String]) -> Result<Vec<Attached>> {
    if names.len() > MAX_ATTACHED {
        bail!("A VM can have at most {MAX_ATTACHED} attached images");
    }
    let mut attached: Vec<Attached> = vec![];
    for name in names {
        if attached.iter().any(|a| &a.name == name) {
            bail!("Image '{name}' is attached twice");
        }
        let image = vmimage::current_file(dirs, name)?
            .with_context(|| format!("No image '{name}' to attach (see 'mbox vmimage list')"))?;
        attached.push(Attached {
            name: name.clone(),
            image,
        });
    }
    Ok(attached)
}

fn clone_name(n: usize) -> String {
    format!("attached-{n}.img")
}

/// Whether `name` is one of the files [`create_files`] makes in a VM
/// directory. (They don't count against disk quotas.)
pub fn is_attached_file(name: &str) -> bool {
    name.starts_with("attached-") && name.ends_with(".img")
}

/// Make what the VM's attached images need in its directory: for krunkit,
/// a clone of each image file.
pub fn create_files(dirs: &Dirs, rec: &VmRecord) -> Result<()> {
    if rec.backend != Backend::Krunkit {
        return Ok(());
    }
    for (n, a) in rec.attached.iter().enumerate() {
        let src = a.image.path(dirs);
        let dest = rec.dir(dirs).join(clone_name(n));
        // An APFS clone where possible. krunkit opens it read-write, and
        // the copy has the store's read-only mode.
        fs::copy(&src, &dest).with_context(|| format!("Can't copy {}", src.display()))?;
        fs::set_permissions(&dest, fs::Permissions::from_mode(0o644))?;
    }
    Ok(())
}

/// The VM's attached images, as its backend attaches them.
pub fn disks(dirs: &Dirs, rec: &VmRecord) -> Vec<Disk> {
    rec.attached
        .iter()
        .enumerate()
        .map(|(n, a)| {
            let (path, serial, device) = match rec.backend {
                Backend::Krunkit => (
                    rec.dir(dirs).join(clone_name(n)),
                    None,
                    // After the root disk, vda.
                    format!("/dev/vd{}", (b'b' + n as u8) as char),
                ),
                Backend::Qemu => {
                    let serial = format!("mbox-image-{n}");
                    let device = format!("/dev/disk/by-id/virtio-{serial}");
                    (a.image.path(dirs), Some(serial), device)
                }
            };
            Disk {
                path,
                serial,
                oem_string: format!(
                    "io.systemd.credential:{CREDENTIAL_PREFIX}{n}={}",
                    describe(&device, a)
                ),
            }
        })
        .collect()
}

/// The credential's value: space-separated `key=value`s.
fn describe(device: &str, a: &Attached) -> String {
    format!(
        "device={device} name={} sha256={} file={}",
        a.name, a.image.sha256, a.image.file
    )
}

/// An attached image as described to the guest.
#[derive(Debug, PartialEq, Eq)]
pub struct Description {
    pub device: String,
    pub name: String,
    pub sha256: String,
    pub file: String,
}

/// Parse a credential's value (see [`describe`]).
pub fn parse_description(value: &str) -> Result<Description> {
    let mut device = None;
    let mut name = None;
    let mut sha256 = None;
    let mut file = None;
    for field in value.split_whitespace() {
        let (key, v) = field
            .split_once('=')
            .with_context(|| format!("Bad attached image description '{value}'"))?;
        let slot = match key {
            "device" => &mut device,
            "name" => &mut name,
            "sha256" => &mut sha256,
            "file" => &mut file,
            // Leave room for more.
            _ => continue,
        };
        *slot = Some(v.to_string());
    }
    match (device, name, sha256, file) {
        (Some(device), Some(name), Some(sha256), Some(file)) => Ok(Description {
            device,
            name,
            sha256,
            file,
        }),
        _ => bail!("Incomplete attached image description '{value}'"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn descriptions() {
        let a = Attached {
            name: "fedora-45".into(),
            image: ImageFile {
                sha256: "ab".repeat(32),
                os: "fedora".into(),
                file: "Fedora-Cloud-Base-Generic-45-1.4.aarch64.qcow2".into(),
                format: "qcow2".into(),
                version: "45".into(),
                arch: "aarch64".into(),
                imported: "t".into(),
                in_place: None,
            },
        };
        let text = describe("/dev/vdb", &a);
        let d = parse_description(&format!("{text} extra=1")).unwrap();
        assert_eq!(
            d,
            Description {
                device: "/dev/vdb".into(),
                name: "fedora-45".into(),
                sha256: "ab".repeat(32),
                file: "Fedora-Cloud-Base-Generic-45-1.4.aarch64.qcow2".into(),
            }
        );
        assert!(parse_description("device=/dev/vdb name=x").is_err());
        assert!(parse_description("device").is_err());
        assert!(is_attached_file(&clone_name(2)));
        assert!(!is_attached_file("disk.raw"));
    }
}
