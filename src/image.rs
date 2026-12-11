//! Sandbox container images: a Containerfile generated from the sandbox's
//! features ([`crate::feature`]), plus files embedded in the binary.

use std::borrow::Cow;
use std::path::Path;

use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};

use crate::argv;
use crate::exec::{Argv, command, echo, find_exe};
use crate::feature::{self, Feature};
use crate::paths::Dirs;
use crate::vm::cloudinit::fedora_repo_files;

pub struct ContextFile {
    pub name: Cow<'static, str>,
    pub contents: Cow<'static, str>,
    pub mode: u32,
}

macro_rules! context_file {
    ($name:literal, $mode:literal) => {
        ContextFile {
            name: Cow::Borrowed($name),
            contents: Cow::Borrowed(include_str!(concat!("../containers/sandbox/", $name))),
            mode: $mode,
        }
    };
}

/// A file from elsewhere in the repository, at the same path in the context.
macro_rules! repo_file {
    ($name:literal) => {
        ContextFile {
            name: Cow::Borrowed($name),
            contents: Cow::Borrowed(include_str!(concat!("../", $name))),
            mode: 0o644,
        }
    };
}

/// The fixed part of the build context for sandbox images. It includes the
/// sources of the in-sandbox client (`client/`), which the Containerfile
/// builds.
const CONTEXT: &[ContextFile] = &[
    context_file!("bashrc", 0o644),
    context_file!("entrypoint.sh", 0o755),
    context_file!("ssh_config", 0o644),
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
fn context_hash(files: &[ContextFile]) -> String {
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

/// The whole build context for an image with `features`, using the
/// Fedora mirror at `mirror` if given.
fn context(features: &[&Feature], mirror: Option<&str>) -> Vec<ContextFile> {
    let mut files: Vec<ContextFile> = CONTEXT
        .iter()
        .map(|f| ContextFile {
            name: f.name.clone(),
            contents: f.contents.clone(),
            mode: f.mode,
        })
        .collect();
    files.push(ContextFile {
        name: "Containerfile".into(),
        contents: feature::containerfile(features, mirror.is_some()).into(),
        mode: 0o644,
    });
    files.push(ContextFile {
        name: "instructions.md".into(),
        contents: feature::instructions(features, mirror.and_then(feature::url_host)).into(),
        mode: 0o644,
    });
    if let Some(mirror) = mirror {
        for (name, contents) in fedora_repo_files(mirror) {
            files.push(ContextFile {
                name: format!("repos/{name}").into(),
                contents: contents.into(),
                mode: 0o644,
            });
        }
    }
    files
}

fn write_context(dir: &Path, files: &[ContextFile]) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    for f in files {
        let path = dir.join(f.name.as_ref());
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&path, f.contents.as_bytes())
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

/// Build `image` with `features` unless an image built from the same
/// context already exists. The context is kept in `build/<image>/` in the
/// data directory, to look at.
pub fn ensure_image(
    dirs: &Dirs,
    image: &str,
    features: &[&Feature],
    mirror: Option<&str>,
) -> Result<()> {
    let podman = find_exe("podman")?;
    let files = context(features, mirror);
    let hash = context_hash(&files);

    let output = command(&argv![
        &podman,
        "image",
        "inspect",
        "--format",
        format!("{{{{index .Labels \"{HASH_LABEL}\"}}}}"),
        image
    ])
    .output()
    .context("Failed to run podman")?;
    let current = output.status.success() && String::from_utf8_lossy(&output.stdout).trim() == hash;

    if !current {
        let dir = dirs.data.join("build").join(image);
        match std::fs::remove_dir_all(&dir) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                return Err(e).with_context(|| format!("Can't remove {}", dir.display()));
            }
            _ => {}
        }
        std::fs::create_dir_all(&dir).with_context(|| format!("Can't create {}", dir.display()))?;
        write_context(&dir, &files)?;
        let args = build_argv(&podman, image, &hash, &dir);
        echo(&args);
        if !command(&args)
            .status()
            .context("Failed to run podman")?
            .success()
        {
            bail!("Image build failed");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_changes_with_contents() {
        let file = |contents: &'static str, mode| ContextFile {
            name: "a".into(),
            contents: contents.into(),
            mode,
        };
        let a = [file("x", 0o644)];
        let b = [file("y", 0o644)];
        let c = [file("x", 0o755)];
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
        let features = feature::resolve(&["tool:baseutils"]).unwrap();
        write_context(dir.path(), &context(&features, Some("https://m.example/f"))).unwrap();
        let ep = std::fs::metadata(dir.path().join("entrypoint.sh")).unwrap();
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(ep.permissions().mode() & 0o777, 0o755);
        assert!(dir.path().join("Containerfile").exists());
        assert!(dir.path().join("client/src/main.rs").exists());
        assert!(dir.path().join("repos/fedora.repo").exists());
        let without = context(&features, None);
        assert!(!without.iter().any(|f| f.name.starts_with("repos/")));
        assert_ne!(context_hash(&without), context_hash(&context(&[], None)));
    }
}
