//! The sandbox container image, built from files embedded in the binary.

use std::path::Path;

use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};

use crate::argv;
use crate::exec::{Argv, command, echo, find_exe};

pub struct ContextFile {
    pub name: &'static str,
    pub contents: &'static str,
    pub mode: u32,
}

macro_rules! context_file {
    ($name:literal, $mode:literal) => {
        ContextFile {
            name: $name,
            contents: include_str!(concat!("../containers/sandbox/", $name)),
            mode: $mode,
        }
    };
}

/// A file from elsewhere in the repository, at the same path in the context.
macro_rules! repo_file {
    ($name:literal) => {
        ContextFile {
            name: $name,
            contents: include_str!(concat!("../", $name)),
            mode: 0o644,
        }
    };
}

/// The build context for the sandbox image. It includes the sources of the
/// in-sandbox client (`client/`), which the Containerfile builds.
pub const CONTEXT: &[ContextFile] = &[
    context_file!("Containerfile", 0o644),
    context_file!("bashrc", 0o644),
    context_file!("entrypoint.sh", 0o755),
    context_file!("policy.yaml", 0o644),
    context_file!("ssh_config", 0o644),
    context_file!("vms.md", 0o644),
    repo_file!("client/Cargo.toml"),
    repo_file!("client/Cargo.lock"),
    repo_file!("client/src/main.rs"),
    repo_file!("client/src/net.rs"),
    repo_file!("src/daemon/protocol.rs"),
];

/// Path of the entrypoint inside the image.
pub const ENTRYPOINT: &str = "/usr/local/bin/entrypoint.sh";

/// Image label holding [`context_hash`] of the context it was built from.
const HASH_LABEL: &str = "mbox.context-hash";

/// Hash identifying the contents of a build context.
pub fn context_hash(files: &[ContextFile]) -> String {
    let mut hasher = Sha256::new();
    for f in files {
        hasher.update(f.name.as_bytes());
        hasher.update([0]);
        hasher.update(f.mode.to_le_bytes());
        hasher.update(f.contents.len().to_le_bytes());
        hasher.update(f.contents.as_bytes());
    }
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub fn image_name(project: &str) -> String {
    format!("{project}-openshell")
}

fn write_context(dir: &Path, files: &[ContextFile]) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    for f in files {
        let path = dir.join(f.name);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&path, f.contents)
            .with_context(|| format!("Can't write {}", path.display()))?;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(f.mode))?;
    }
    Ok(())
}

fn build_argv(podman: &Path, image: &str, hash: &str, dir: &Path) -> Argv {
    argv![
        podman,
        "build",
        "--label",
        format!("{HASH_LABEL}={hash}"),
        "-t",
        image,
        dir
    ]
}

/// Build the image for `project` unless an image built from the current
/// context already exists. Returns the image name.
pub fn ensure_image(project: &str) -> Result<String> {
    let image = image_name(project);
    let podman = find_exe("podman")?;
    let hash = context_hash(CONTEXT);

    let output = command(&argv![
        &podman,
        "image",
        "inspect",
        "--format",
        format!("{{{{index .Labels \"{HASH_LABEL}\"}}}}"),
        &image
    ])
    .output()
    .context("Failed to run podman")?;
    let current = output.status.success() && String::from_utf8_lossy(&output.stdout).trim() == hash;

    if !current {
        let dir = tempfile::Builder::new().prefix("mbox-build-").tempdir()?;
        write_context(dir.path(), CONTEXT)?;
        let args = build_argv(&podman, &image, &hash, dir.path());
        echo(&args);
        if !command(&args)
            .status()
            .context("Failed to run podman")?
            .success()
        {
            bail!("Image build failed");
        }
    }
    Ok(image)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_changes_with_contents() {
        let a = [ContextFile {
            name: "a",
            contents: "x",
            mode: 0o644,
        }];
        let b = [ContextFile {
            name: "a",
            contents: "y",
            mode: 0o644,
        }];
        let c = [ContextFile {
            name: "a",
            contents: "x",
            mode: 0o755,
        }];
        assert_eq!(context_hash(&a).len(), 64);
        assert_ne!(context_hash(&a), context_hash(&b));
        assert_ne!(context_hash(&a), context_hash(&c));
    }

    #[test]
    fn context_has_all_client_sources() {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("client/src");
        for entry in std::fs::read_dir(src).unwrap() {
            let name = format!(
                "client/src/{}",
                entry.unwrap().file_name().to_string_lossy()
            );
            assert!(
                CONTEXT.iter().any(|f| f.name == name),
                "{name} is missing from CONTEXT"
            );
        }
    }

    #[test]
    fn writes_context() {
        let dir = tempfile::tempdir().unwrap();
        write_context(dir.path(), CONTEXT).unwrap();
        let ep = std::fs::metadata(dir.path().join("entrypoint.sh")).unwrap();
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(ep.permissions().mode() & 0o777, 0o755);
        assert!(dir.path().join("Containerfile").exists());
        assert!(dir.path().join("client/src/main.rs").exists());
    }
}
