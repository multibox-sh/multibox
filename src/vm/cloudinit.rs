//! Cloud-init configuration ("NoCloud" ISO) for new VMs.

use std::fs;
use std::path::Path;

use anyhow::{Context, Result, bail};
use serde_json::json;

use crate::argv;
use crate::config::Config;
use crate::exec::{find_exe, run};

pub struct Rhel {
    pub org_id: String,
    pub activation_key: String,
}

/// What the guest's OS needs from cloud-init.
pub enum Os {
    /// Registered with Red Hat, which gives it the RHEL repositories.
    Rhel(Rhel),
    /// With a mirror (`fedora.mirror`), the `fedora` and `updates`
    /// repositories use it instead of mirrormanager's metalinks, which a
    /// sandbox's VMs can't reach.
    Fedora { mirror: Option<String> },
}

/// `fedora.mirror` from multibox.toml: the URL of a Fedora mirror's
/// `linux` directory (with `releases/` and `updates/`), e.g.
/// `https://dl.fedoraproject.org/pub/fedora/linux`.
pub fn fedora_mirror(config: &Config) -> Result<Option<String>> {
    let Some(url) = config.get("fedora.mirror")? else {
        return Ok(None);
    };
    let url = url.trim().trim_end_matches('/');
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        bail!(
            "fedora.mirror must be an http(s) URL, e.g. \
             https://dl.fedoraproject.org/pub/fedora/linux"
        );
    }
    Ok(Some(url.to_string()))
}

/// Repo files for `/etc/yum.repos.d/` that use `mirror` for the `fedora`
/// and `updates` repositories, as (file name, contents). Also used for
/// sandbox images.
pub fn fedora_repo_files(mirror: &str) -> [(&'static str, String); 2] {
    [
        (
            "fedora.repo",
            fedora_repo(
                "fedora",
                "Fedora $releasever - $basearch",
                &format!("{mirror}/releases/$releasever/Everything/$basearch/os/"),
            ),
        ),
        (
            "fedora-updates.repo",
            fedora_repo(
                "updates",
                "Fedora $releasever - $basearch - Updates",
                &format!("{mirror}/updates/$releasever/Everything/$basearch/"),
            ),
        ),
    ]
}

/// Disables the openh264 repository, which is only available through
/// mirrormanager.
pub const DISABLE_OPENH264: &str = "dnf config-manager setopt fedora-cisco-openh264.enabled=0";

/// A repo file for `/etc/yum.repos.d/`, replacing the one of the same name
/// that Fedora ships in `/usr/share/dnf5/repos.d/`: the same repository,
/// but from `baseurl` (and without `countme`, which is for
/// mirrormanager).
fn fedora_repo(id: &str, name: &str, baseurl: &str) -> String {
    format!(
        "[{id}]\n\
         name={name}\n\
         baseurl={baseurl}\n\
         enabled=1\n\
         metadata_expire=7d\n\
         repo_gpgcheck=0\n\
         type=rpm\n\
         gpgcheck=1\n\
         gpgkey=file:///usr/share/pki/rpm-gpg/RPM-GPG-KEY-fedora-$releasever-$basearch\n\
         skip_if_unavailable=False\n"
    )
}

pub fn meta_data(hostname: &str) -> String {
    format!("instance-id: {hostname}\nlocal-hostname: {hostname}\n")
}

/// The user created in every VM, with sudo and the host user's ssh key.
pub const USER: &str = "mbox";

/// Written to the guest console (`hvc0`) once the first boot's
/// configuration is done and on disk.
pub const DONE_MARKER: &str = "mbox-cloud-init-done";

/// The user-data document. It is written as JSON (which is valid YAML),
/// so all values are properly escaped.
pub fn user_data(hostname: &str, ssh_key: &str, os: &Os) -> String {
    let mut doc = json!({
        "hostname": hostname,
        "users": [{
            "name": USER,
            "groups": "wheel",
            "sudo": "ALL=(ALL) NOPASSWD:ALL",
            "shell": "/bin/bash",
            "ssh_authorized_keys": [ssh_key],
        }],
        "runcmd": [
            // Don't run cloud-init again on later boots
            "systemctl disable cloud-init.service cloud-config.service \
             cloud-final.service cloud-init-local.service",
            "touch /etc/cloud/cloud-init.disabled",
            // Send console output (kernel and boot messages) to the
            // virtio console, which is logged on the host.
            "grubby --update-kernel=ALL --args=console=hvc0",
            // Tell the host the first boot is done; until then it keeps
            // attaching the cloud-init ISO.
            format!("sync && echo {DONE_MARKER} > /dev/hvc0"),
        ],
    });
    match os {
        Os::Rhel(rhel) => {
            doc["rh_subscription"] = json!({
                "activation-key": rhel.activation_key,
                "org": rhel.org_id,
            });
        }
        Os::Fedora { mirror: None } => {}
        Os::Fedora {
            mirror: Some(mirror),
        } => {
            doc["write_files"] = fedora_repo_files(mirror)
                .iter()
                .map(|(name, content)| {
                    json!({"path": format!("/etc/yum.repos.d/{name}"), "content": content})
                })
                .collect();
            doc["runcmd"]
                .as_array_mut()
                .unwrap()
                .insert(0, DISABLE_OPENH264.into());
        }
    }
    format!(
        "#cloud-config\n{}\n",
        serde_json::to_string_pretty(&doc).unwrap()
    )
}

/// Write a cloud-init ISO (volume label CIDATA) to `iso`.
pub fn make_iso(iso: &Path, meta_data: &str, user_data: &str) -> Result<()> {
    let tmp = tempfile::tempdir()?;
    fs::write(tmp.path().join("meta-data"), meta_data)?;
    fs::write(tmp.path().join("user-data"), user_data)?;
    let args = if cfg!(target_os = "macos") {
        argv![
            find_exe("hdiutil")?,
            "makehybrid",
            "-o",
            iso,
            "-iso",
            "-joliet",
            "-default-volume-name",
            "CIDATA",
            tmp.path()
        ]
    } else {
        argv![
            find_exe("xorriso").context("xorriso is required (dnf install xorriso)")?,
            "-as",
            "mkisofs",
            "-output",
            iso,
            "-volid",
            "CIDATA",
            "-joliet",
            "-rock",
            tmp.path()
        ]
    };
    run(&args)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_data_contents() {
        let rhel = Rhel {
            org_id: "123".into(),
            activation_key: "key \"x\"".into(),
        };
        let text = user_data("test", "ssh-ed25519 AAAA me@host", &Os::Rhel(rhel));
        assert!(text.starts_with("#cloud-config\n{"));
        let doc: serde_json::Value =
            serde_json::from_str(text.strip_prefix("#cloud-config\n").unwrap()).unwrap();
        assert_eq!(doc["hostname"], "test");
        assert_eq!(doc["users"][0]["name"], "mbox");
        assert_eq!(
            doc["users"][0]["ssh_authorized_keys"][0],
            "ssh-ed25519 AAAA me@host"
        );
        assert_eq!(doc["rh_subscription"]["activation-key"], "key \"x\"");
        assert_eq!(doc["rh_subscription"]["org"], "123");
        assert!(!text.contains("avahi"));
        assert!(
            doc["runcmd"]
                .as_array()
                .unwrap()
                .last()
                .unwrap()
                .as_str()
                .unwrap()
                .contains(DONE_MARKER)
        );
        let fedora = user_data("t", "k", &Os::Fedora { mirror: None });
        assert!(!fedora.contains("rh_subscription"));
        assert!(!fedora.contains("write_files"));
    }

    #[test]
    fn fedora_with_mirror() {
        let text = user_data(
            "t",
            "k",
            &Os::Fedora {
                mirror: Some("https://mirror.example/fedora/linux".into()),
            },
        );
        let doc: serde_json::Value =
            serde_json::from_str(text.strip_prefix("#cloud-config\n").unwrap()).unwrap();
        let files = doc["write_files"].as_array().unwrap();
        assert_eq!(files[0]["path"], "/etc/yum.repos.d/fedora.repo");
        let fedora = files[0]["content"].as_str().unwrap();
        assert!(fedora.starts_with("[fedora]\n"), "{fedora}");
        assert!(fedora.contains(
            "\nbaseurl=https://mirror.example/fedora/linux/releases/$releasever/Everything/$basearch/os/\n"
        ));
        assert!(!fedora.contains("metalink"));
        let updates = files[1]["content"].as_str().unwrap();
        assert!(updates.starts_with("[updates]\n"));
        assert!(updates.contains("/updates/$releasever/Everything/$basearch/\n"));
        let runcmd = doc["runcmd"].as_array().unwrap();
        assert!(runcmd[0].as_str().unwrap().contains("openh264.enabled=0"));
        assert!(
            runcmd
                .last()
                .unwrap()
                .as_str()
                .unwrap()
                .contains(DONE_MARKER)
        );
    }

    #[test]
    fn mirror_config() {
        let (_tmp, dirs) = crate::paths::test_dirs();
        let mut config = Config::load(&dirs).unwrap();
        assert_eq!(fedora_mirror(&config).unwrap(), None);
        config
            .set("fedora.mirror", "https://m.example/fedora/linux/")
            .unwrap();
        assert_eq!(
            fedora_mirror(&config).unwrap().as_deref(),
            Some("https://m.example/fedora/linux")
        );
        config.set("fedora.mirror", "m.example/fedora").unwrap();
        assert!(fedora_mirror(&config).is_err());
    }

    #[test]
    fn iso() {
        let tmp = tempfile::tempdir().unwrap();
        let iso = tmp.path().join("ci.iso");
        if make_iso(&iso, "a", "b").is_ok() {
            assert!(iso.metadata().unwrap().len() > 0);
        }
    }
}
