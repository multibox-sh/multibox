//! Virtual machines.
//!
//! Each VM lives in `vms/<slug>/` under the data directory, described by
//! `vm.json` ([`VmRecord`]) together with its disk, cloud-init ISO and any
//! backend-specific files. The backend is vfkit on macOS and libvirt on
//! Linux.

pub mod cloudinit;
mod dhcp;
mod libvirt;
mod ssh_proxy;
mod vfkit;

pub use ssh_proxy::ssh_proxy;

use std::fmt;
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};

use crate::config::Config;
use crate::paths::{Dirs, now, read_json, write_json};
use crate::project::is_valid_slug;
use crate::vmimage::{self, ImageFile};

const RECORD: &str = "vm.json";
const ISO: &str = "cloudinit.iso";
const MAX_SLUG_LEN: usize = 63;
const IP_TIMEOUT: Duration = Duration::from_secs(60);
const IP_POLL: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Backend {
    Vfkit,
    Libvirt,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VmRecord {
    pub slug: String,
    pub image_name: String,
    /// The image file the VM was created from; its data is kept until
    /// the VM is deleted.
    pub image: ImageFile,
    pub backend: Backend,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mac: Option<String>,
    pub created: String,
}

impl VmRecord {
    pub fn dir(&self, dirs: &Dirs) -> PathBuf {
        dirs.vm(&self.slug)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VmState {
    Running,
    Stopped,
    Other(String),
}

impl fmt::Display for VmState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            VmState::Running => f.write_str("running"),
            VmState::Stopped => f.write_str("stopped"),
            VmState::Other(s) => f.write_str(s),
        }
    }
}

impl Backend {
    pub fn host() -> Backend {
        if cfg!(target_os = "macos") {
            Backend::Vfkit
        } else {
            Backend::Libvirt
        }
    }

    fn check_prerequisites(self) -> Result<()> {
        match self {
            Backend::Vfkit => vfkit::check_prerequisites(),
            Backend::Libvirt => libvirt::check_prerequisites(),
        }
    }

    /// Path of the base image to create a VM from.
    fn base_image(self, dirs: &Dirs, image: &ImageFile) -> Result<PathBuf> {
        match self {
            Backend::Vfkit => vmimage::raw_path(dirs, image),
            Backend::Libvirt => Ok(image.path(dirs)),
        }
    }

    /// Create the VM's disk from `base` and start it.
    fn create(self, dirs: &Dirs, rec: &VmRecord, base: &std::path::Path) -> Result<()> {
        match self {
            Backend::Vfkit => vfkit::create(dirs, rec, base),
            Backend::Libvirt => libvirt::create(dirs, rec, base),
        }
    }

    pub fn state(self, dirs: &Dirs, rec: &VmRecord) -> Result<VmState> {
        match self {
            Backend::Vfkit => Ok(vfkit::state(dirs, rec)),
            Backend::Libvirt => libvirt::state(rec),
        }
    }

    /// The VM's current IP address, if known (no waiting).
    pub fn ip(self, rec: &VmRecord) -> Result<Option<String>> {
        match self {
            Backend::Vfkit => vfkit::ip(rec),
            Backend::Libvirt => libvirt::ip(rec),
        }
    }

    fn start(self, dirs: &Dirs, rec: &VmRecord) -> Result<()> {
        match self {
            Backend::Vfkit => vfkit::start(dirs, rec),
            Backend::Libvirt => libvirt::start(rec),
        }
    }

    fn stop(self, dirs: &Dirs, rec: &VmRecord) -> Result<()> {
        match self {
            Backend::Vfkit => vfkit::stop(dirs, rec),
            Backend::Libvirt => libvirt::stop(rec),
        }
    }

    /// Stop the VM and remove anything the backend keeps outside the VM
    /// directory.
    fn delete(self, dirs: &Dirs, rec: &VmRecord) -> Result<()> {
        match self {
            Backend::Vfkit => vfkit::stop(dirs, rec),
            Backend::Libvirt => libvirt::delete(rec),
        }
    }
}

fn validate_slug(slug: &str) -> Result<()> {
    if !is_valid_slug(slug) {
        bail!(
            "Invalid VM name '{slug}': use lowercase letters, digits and '-' \
             (not at the start or end)"
        );
    }
    if slug.len() > MAX_SLUG_LEN {
        bail!("VM names are limited to {MAX_SLUG_LEN} characters");
    }
    Ok(())
}

/// All VMs, sorted by name. Unreadable records are reported and skipped.
pub fn records(dirs: &Dirs) -> Result<Vec<VmRecord>> {
    let vms = dirs.vms();
    let entries = match fs::read_dir(&vms) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(e).with_context(|| format!("Can't read {}", vms.display())),
    };
    let mut records = vec![];
    for entry in entries {
        let path = entry?.path().join(RECORD);
        match read_json::<VmRecord>(&path) {
            Ok(Some(rec)) => records.push(rec),
            Ok(None) => {}
            Err(e) => eprintln!("mbox: {e:#}"),
        }
    }
    records.sort_by(|a, b| a.slug.cmp(&b.slug));
    Ok(records)
}

fn record(dirs: &Dirs, slug: &str) -> Result<VmRecord> {
    let rec: VmRecord =
        read_json(&dirs.vm(slug).join(RECORD))?.ok_or_else(|| anyhow!("No VM '{slug}'"))?;
    if rec.backend != Backend::host() {
        bail!(
            "VM '{slug}' uses {:?}, which isn't supported on this machine",
            rec.backend
        );
    }
    Ok(rec)
}

fn username() -> Result<String> {
    if let Ok(user) = std::env::var("USER")
        && !user.is_empty()
    {
        return Ok(user);
    }
    Ok(crate::exec::run(&crate::argv!["id", "-un"])?
        .trim()
        .to_string())
}

fn ssh_public_key() -> Result<String> {
    let home = PathBuf::from(std::env::var_os("HOME").context("HOME is not set")?);
    for name in ["id_ed25519.pub", "id_rsa.pub"] {
        let path = home.join(".ssh").join(name);
        if path.exists() {
            return Ok(fs::read_to_string(&path)
                .with_context(|| format!("Can't read {}", path.display()))?
                .trim()
                .to_string());
        }
    }
    bail!("No SSH public key found; expected ~/.ssh/id_ed25519.pub or ~/.ssh/id_rsa.pub")
}

fn random_mac() -> Result<String> {
    let mut bytes = [0u8; 3];
    getrandom::fill(&mut bytes).map_err(|e| anyhow!("Can't get random bytes: {e}"))?;
    Ok(format!(
        "52:54:00:{:02x}:{:02x}:{:02x}",
        bytes[0], bytes[1], bytes[2]
    ))
}

pub fn create(dirs: &Dirs, image_name: &str, slug: &str) -> Result<()> {
    validate_slug(slug)?;
    let dir = dirs.vm(slug);
    if dir.exists() {
        bail!("VM '{slug}' already exists");
    }
    let config = Config::load(dirs)?;
    let image_config = config
        .vmimage(image_name)
        .with_context(|| format!("No image '{image_name}' (see 'mbox vmimage list')"))?;
    if image_config.os != "rhel" {
        bail!(
            "Image '{image_name}' has unsupported OS '{}'",
            image_config.os
        );
    }
    let image = vmimage::current_file(dirs, image_name)?.with_context(|| {
        format!("Image '{image_name}' has no file; add one with 'mbox vmimage update'")
    })?;
    let rhel = cloudinit::Rhel {
        org_id: config.require("rhel.org_id")?,
        activation_key: config.require("rhel.activation_key")?,
    };
    let user = username()?;
    let ssh_key = ssh_public_key()?;

    let backend = Backend::host();
    backend.check_prerequisites()?;
    let base = backend.base_image(dirs, &image)?;

    let rec = VmRecord {
        slug: slug.into(),
        image_name: image_name.into(),
        image,
        backend,
        mac: match backend {
            Backend::Vfkit => Some(random_mac()?),
            Backend::Libvirt => None,
        },
        created: now(),
    };
    fs::create_dir_all(&dir).with_context(|| format!("Can't create {}", dir.display()))?;
    write_json(&dir.join(RECORD), &rec)?;

    let result = cloudinit::make_iso(
        &dir.join(ISO),
        &cloudinit::meta_data(slug),
        &cloudinit::user_data(slug, &user, &ssh_key, Some(&rhel)),
    )
    .and_then(|()| backend.create(dirs, &rec, &base));
    if let Err(e) = result {
        bail!("{e:#}\nClean up with: mbox vm delete {slug}");
    }

    eprintln!("Waiting for an IP address...");
    let deadline = Instant::now() + IP_TIMEOUT;
    loop {
        if let Some(ip) = backend.ip(&rec)? {
            eprintln!("VM '{slug}' is booting; cloud-init may take a minute to finish.");
            println!("ssh {user}@{ip}");
            return Ok(());
        }
        if Instant::now() >= deadline {
            eprintln!(
                "VM '{slug}' didn't get an IP address within {}s; check 'mbox list' later",
                IP_TIMEOUT.as_secs()
            );
            return Ok(());
        }
        std::thread::sleep(IP_POLL);
    }
}

pub fn start(dirs: &Dirs, slug: &str) -> Result<()> {
    let rec = record(dirs, slug)?;
    rec.backend.start(dirs, &rec)
}

pub fn stop(dirs: &Dirs, slug: &str) -> Result<()> {
    let rec = record(dirs, slug)?;
    rec.backend.stop(dirs, &rec)
}

pub fn delete(dirs: &Dirs, slug: &str) -> Result<()> {
    let dir = dirs.vm(slug);
    if !dir.exists() {
        bail!("No VM '{slug}'");
    }
    // A directory without a record is left over from a create that failed
    // before anything was started.
    if dir.join(RECORD).exists() {
        let rec = record(dirs, slug)?;
        rec.backend.delete(dirs, &rec)?;
    }
    fs::remove_dir_all(&dir).with_context(|| format!("Can't remove {}", dir.display()))?;
    eprintln!("Deleted VM '{slug}'");
    vmimage::prune(dirs, &Config::load(dirs)?)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn write_record(dirs: &Dirs, slug: &str, image_name: &str, image: &ImageFile) {
        let rec = VmRecord {
            slug: slug.into(),
            image_name: image_name.into(),
            image: image.clone(),
            backend: Backend::host(),
            mac: None,
            created: now(),
        };
        write_json(&dirs.vm(slug).join(RECORD), &rec).unwrap();
    }

    #[test]
    fn slugs() {
        assert!(validate_slug("rhel-test").is_ok());
        assert!(validate_slug("a.b").is_err());
        assert!(validate_slug("-a").is_err());
        assert!(validate_slug(&"a".repeat(64)).is_err());
    }

    #[test]
    fn mac() {
        let mac = random_mac().unwrap();
        assert!(mac.starts_with("52:54:00:"));
        assert_eq!(mac.len(), 17);
    }

    #[test]
    fn record_round_trip() {
        let (_tmp, dirs) = crate::paths::test_dirs();
        let image = ImageFile {
            sha256: "0".repeat(64),
            file: "rhel-10.2-aarch64-kvm.qcow2".into(),
            format: "qcow2".into(),
            version: "10.2".into(),
            arch: "aarch64".into(),
            imported: now(),
        };
        write_record(&dirs, "b", "img", &image);
        write_record(&dirs, "a", "img", &image);
        fs::create_dir_all(dirs.vm("leftover")).unwrap();
        let recs = records(&dirs).unwrap();
        assert_eq!(
            recs.iter().map(|r| r.slug.as_str()).collect::<Vec<_>>(),
            ["a", "b"]
        );
        assert_eq!(record(&dirs, "a").unwrap(), recs[0]);
        assert!(record(&dirs, "leftover").is_err());
        delete(&dirs, "leftover").unwrap();
        assert!(!dirs.vm("leftover").exists());
    }
}
