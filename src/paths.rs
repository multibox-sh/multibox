//! Where multibox keeps its configuration and data.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use serde::Serialize;
use serde::de::DeserializeOwned;

/// The configuration and data directories. XDG locations are used on all
/// platforms (including macOS).
#[derive(Clone, Debug)]
pub struct Dirs {
    pub config: PathBuf,
    pub data: PathBuf,
    /// Sockets and other state that doesn't outlive the processes using
    /// it. Kept short: unix socket paths are limited to 104 bytes on macOS.
    pub runtime: PathBuf,
}

fn xdg_dir(var: &str, default: &str) -> Result<PathBuf> {
    if let Some(dir) = std::env::var_os(var).filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(dir));
    }
    let home = std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .ok_or_else(|| anyhow!("HOME is not set"))?;
    Ok(PathBuf::from(home).join(default))
}

impl Dirs {
    pub fn from_env() -> Result<Dirs> {
        Ok(Dirs {
            config: xdg_dir("XDG_CONFIG_HOME", ".config")?.join("multibox"),
            data: xdg_dir("XDG_DATA_HOME", ".local/share")?.join("multibox"),
            runtime: runtime_dir(),
        })
    }

    pub fn config_file(&self) -> PathBuf {
        self.config.join("multibox.toml")
    }

    pub fn images(&self) -> PathBuf {
        self.data.join("images")
    }

    pub fn vms(&self) -> PathBuf {
        self.data.join("vms")
    }

    pub fn vm(&self, slug: &str) -> PathBuf {
        self.vms().join(slug)
    }

    /// The runtime directory, created if needed.
    pub fn runtime_dir(&self) -> Result<PathBuf> {
        ensure_private_dir(&self.runtime)?;
        Ok(self.runtime.clone())
    }

    /// Runtime directory for a VM's sockets, created if needed.
    pub fn vm_runtime(&self, slug: &str) -> Result<PathBuf> {
        let dir = self.runtime_dir()?.join("vms").join(slug);
        std::fs::create_dir_all(&dir).with_context(|| format!("Can't create {}", dir.display()))?;
        Ok(dir)
    }
}

/// `$XDG_RUNTIME_DIR/multibox`, or `/tmp/mbox-<uid>` (macOS has no
/// equivalent, and `$TMPDIR` there is too long for socket paths).
fn runtime_dir() -> PathBuf {
    match std::env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty()) {
        Some(dir) => PathBuf::from(dir).join("multibox"),
        None => PathBuf::from(format!("/tmp/mbox-{}", rustix::process::getuid().as_raw())),
    }
}

/// Create `dir` with mode 0700 if it doesn't exist, and check that it is
/// a directory owned by us that no one else can get into (it may be in a
/// shared directory like /tmp).
fn ensure_private_dir(dir: &Path) -> Result<()> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};
    match std::fs::DirBuilder::new().mode(0o700).create(dir) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e).with_context(|| format!("Can't create {}", dir.display())),
    }
    let meta =
        std::fs::symlink_metadata(dir).with_context(|| format!("Can't read {}", dir.display()))?;
    if !meta.is_dir()
        || meta.uid() != rustix::process::getuid().as_raw()
        || meta.mode() & 0o077 != 0
    {
        bail!(
            "{} must be a directory owned by you with mode 0700",
            dir.display()
        );
    }
    Ok(())
}

/// Write `contents` to `path` by writing a temporary file in the same
/// directory and renaming it into place.
pub fn write_atomic(path: &Path, contents: &[u8]) -> Result<()> {
    let dir = path.parent().context("path has no parent")?;
    std::fs::create_dir_all(dir).with_context(|| format!("Can't create {}", dir.display()))?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    std::io::Write::write_all(&mut tmp, contents)?;
    tmp.persist(path)
        .with_context(|| format!("Can't write {}", path.display()))?;
    Ok(())
}

pub fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let mut text = serde_json::to_string_pretty(value)?;
    text.push('\n');
    write_atomic(path, text.as_bytes())
}

/// Read a JSON file; Ok(None) if it doesn't exist.
pub fn read_json<T: DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .with_context(|| format!("Can't parse {}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("Can't read {}", path.display())),
    }
}

/// Current time as an RFC 3339 timestamp.
pub fn now() -> String {
    humantime::format_rfc3339_seconds(std::time::SystemTime::now()).to_string()
}

#[cfg(test)]
pub(crate) fn test_dirs() -> (tempfile::TempDir, Dirs) {
    let tmp = tempfile::tempdir().unwrap();
    let dirs = Dirs {
        config: tmp.path().join("config"),
        data: tmp.path().join("data"),
        runtime: tmp.path().join("run"),
    };
    (tmp, dirs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_round_trip() {
        let (_tmp, dirs) = test_dirs();
        let path = dirs.data.join("a/b.json");
        assert_eq!(read_json::<Vec<u32>>(&path).unwrap(), None);
        write_json(&path, &vec![1, 2]).unwrap();
        assert_eq!(read_json::<Vec<u32>>(&path).unwrap(), Some(vec![1, 2]));
    }
}
