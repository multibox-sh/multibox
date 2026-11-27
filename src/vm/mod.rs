//! Virtual machines.
//!
//! Each VM lives in `vms/<slug>/` under the data directory, described by
//! `vm.json` ([`VmRecord`]) together with its disk, cloud-init ISO and any
//! backend-specific files.
//!
//! VMs are run by the daemon ([`manager`]), which is the parent of every
//! VM process; the `mbox vm` commands here are its clients. Each VM uses a
//! [`Backend`], chosen when it is created: krunkit by default, or qemu
//! (experimental) with `vm.backend = "qemu"` in multibox.toml. VMs
//! currently only work on macOS.

pub mod cloudinit;
mod gvproxy;
mod krunkit;
mod machine;
pub mod manager;
mod netrelay;
pub(crate) mod process;
mod qemu;
mod ssh_proxy;

pub use ssh_proxy::ssh_proxy;

use std::fmt;
use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};

use crate::config::Config;
use crate::daemon::client;
use crate::daemon::protocol::{Created, Request};
use crate::paths::{Dirs, read_json, write_json};
use crate::project::is_valid_slug;
use crate::vmimage::{self, ImageFile};

const RECORD: &str = "vm.json";
const ISO: &str = "cloudinit.iso";
const MAX_SLUG_LEN: usize = 63;
/// Memory for each VM.
pub const MEMORY_MIB: u64 = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Backend {
    Krunkit,
    Qemu,
}

impl fmt::Display for Backend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Backend::Krunkit => "krunkit",
            Backend::Qemu => "qemu",
        })
    }
}

impl Backend {
    /// The backend for new VMs: `vm.backend` in multibox.toml, else the
    /// platform's default.
    fn for_new_vm(config: &Config) -> Result<Backend> {
        match config.get("vm.backend")?.as_deref() {
            None if cfg!(target_os = "macos") => Ok(Backend::Krunkit),
            None => Ok(Backend::Qemu),
            Some("krunkit") => Ok(Backend::Krunkit),
            Some("qemu") => Ok(Backend::Qemu),
            Some(other) => bail!("Unknown vm.backend '{other}' (use 'krunkit' or 'qemu')"),
        }
    }

    fn check_prerequisites(self) -> Result<()> {
        match self {
            Backend::Krunkit => krunkit::check_prerequisites(),
            Backend::Qemu => qemu::check_prerequisites(),
        }?;
        gvproxy::exe()?;
        Ok(())
    }

    /// Create the VM's disk from its image.
    fn create_disk(self, dirs: &Dirs, rec: &VmRecord, say: &dyn Fn(&str)) -> Result<()> {
        match self {
            Backend::Krunkit => {
                if !vmimage::raw_path_exists(dirs, &rec.image) {
                    say(&format!(
                        "Converting {} to raw (only needed once)...",
                        rec.image.file
                    ));
                }
                krunkit::create_disk(dirs, rec, &vmimage::raw_path(dirs, &rec.image)?)
            }
            Backend::Qemu => qemu::create_disk(dirs, rec, &rec.image),
        }
    }

    fn command(self, spec: &machine::Spec) -> Result<machine::VmCommand> {
        match self {
            Backend::Krunkit => krunkit::command(spec),
            Backend::Qemu => qemu::command(spec),
        }
    }

    /// The name of the VM's process (for checking a pid).
    fn process_name(self) -> &'static str {
        match self {
            Backend::Krunkit => "krunkit",
            Backend::Qemu => qemu::QEMU,
        }
    }

    fn log_name(self) -> &'static str {
        match self {
            Backend::Krunkit => "krunkit.log",
            Backend::Qemu => "qemu.log",
        }
    }
}

/// The sandbox a VM belongs to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Owner {
    /// The sandbox's OpenShell id. A VM whose sandbox's name has been
    /// reused by a new sandbox (with a new id) is stale.
    pub sandbox_id: String,
    pub sandbox_name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VmRecord {
    /// The VM's key: its directory name. `<name>` for a host VM, or
    /// `<name>.<sandbox name>` for a sandbox's VM.
    pub slug: String,
    pub image_name: String,
    /// The image file the VM was created from; its data is kept until
    /// the VM is deleted.
    pub image: ImageFile,
    pub backend: Backend,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mac: Option<String>,
    pub created: String,
    /// The first boot (cloud-init) has finished, so the cloud-init ISO is
    /// no longer needed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub provisioned: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<Owner>,
}

impl VmRecord {
    pub fn dir(&self, dirs: &Dirs) -> PathBuf {
        dirs.vm(&self.slug)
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

/// Validate a VM key: a VM name, or `<name>.<sandbox name>`. Keys are
/// used in socket paths, so the whole key is limited to [`MAX_SLUG_LEN`].
fn validate_key(key: &str) -> Result<()> {
    match key.split_once('.') {
        None => validate_slug(key),
        Some((name, sandbox)) => {
            validate_slug(name)?;
            if !is_valid_slug(sandbox) {
                bail!("Invalid VM name '{key}'");
            }
            if key.len() > MAX_SLUG_LEN {
                bail!(
                    "VM names are limited to {MAX_SLUG_LEN} characters, including the sandbox name"
                );
            }
            Ok(())
        }
    }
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

fn find_record(dirs: &Dirs, slug: &str) -> Result<Option<VmRecord>> {
    read_json(&dirs.vm(slug).join(RECORD))
}

fn write_record(dirs: &Dirs, rec: &VmRecord) -> Result<()> {
    write_json(&rec.dir(dirs).join(RECORD), rec)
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

pub fn create(dirs: &Dirs, image: &str, slug: &str) -> Result<()> {
    validate_slug(slug)?;
    let ssh_key = ssh_public_key()?;
    let created: Created = client::request(
        dirs,
        Request::Create {
            image: image.into(),
            slug: slug.into(),
            ssh_key,
        },
    )?;
    println!("ssh {}", created.hostname);
    Ok(())
}

pub fn start(dirs: &Dirs, slug: &str) -> Result<()> {
    client::request(dirs, Request::Start { slug: slug.into() })
}

pub fn stop(dirs: &Dirs, slug: &str) -> Result<()> {
    client::request(dirs, Request::Stop { slug: slug.into() })
}

pub fn restart(dirs: &Dirs, slug: &str) -> Result<()> {
    client::request(dirs, Request::Restart { slug: slug.into() })
}

pub fn delete(dirs: &Dirs, slug: &str) -> Result<()> {
    client::request(dirs, Request::Delete { slug: slug.into() })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::paths::now;

    pub fn write_record(dirs: &Dirs, slug: &str, image_name: &str, image: &ImageFile) {
        let rec = VmRecord {
            slug: slug.into(),
            image_name: image_name.into(),
            image: image.clone(),
            backend: Backend::Krunkit,
            mac: None,
            created: now(),
            provisioned: false,
            owner: None,
        };
        super::write_record(dirs, &rec).unwrap();
    }

    #[test]
    fn slugs() {
        assert!(validate_slug("rhel-test").is_ok());
        assert!(validate_slug("a.b").is_err());
        assert!(validate_slug("-a").is_err());
        assert!(validate_slug(&"a".repeat(64)).is_err());
    }

    #[test]
    fn keys() {
        assert!(validate_key("rhel-test").is_ok());
        assert!(validate_key("rhel-test.mcp-fix").is_ok());
        assert!(validate_key("a.b.c").is_err());
        assert!(validate_key(".b").is_err());
        assert!(validate_key("a.").is_err());
        assert!(validate_key("a.B").is_err());
        assert!(validate_key(&format!("{}.mcp-fix", "a".repeat(55))).is_ok());
        assert!(validate_key(&format!("{}.mcp-fix", "a".repeat(56))).is_err());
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
        assert_eq!(find_record(&dirs, "a").unwrap().unwrap(), recs[0]);
        assert!(find_record(&dirs, "leftover").unwrap().is_none());
    }
}
