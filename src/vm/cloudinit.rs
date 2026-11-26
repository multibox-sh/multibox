//! Cloud-init configuration ("NoCloud" ISO) for new VMs.

use std::fs;
use std::path::Path;

use anyhow::{Context, Result};
use serde_json::json;

use crate::argv;
use crate::exec::{find_exe, run};

pub struct Rhel {
    pub org_id: String,
    pub activation_key: String,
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
pub fn user_data(hostname: &str, ssh_key: &str, rhel: Option<&Rhel>) -> String {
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
    if let Some(rhel) = rhel {
        doc["rh_subscription"] = json!({
            "activation-key": rhel.activation_key,
            "org": rhel.org_id,
        });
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
        let text = user_data("test", "ssh-ed25519 AAAA me@host", Some(&rhel));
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
        assert!(user_data("t", "k", None).find("rh_subscription").is_none());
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
