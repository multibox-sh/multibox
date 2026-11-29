//! VM images.
//!
//! An image's configuration (description, OS) lives in `multibox.toml`.
//! Which file it currently points to is state, kept in
//! `images/<name>.json`, and the file itself is stored in
//! `images/<sha256>/<basename>`. VMs record the sha256 of the image they
//! were created from, keeping that data alive until they are deleted.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::config::{Config, VmImageConfig};
use crate::paths::{Dirs, now, read_json, write_json};
use crate::vm;

/// The image file an image name currently points to (also copied into
/// each VM's record).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImageFile {
    pub sha256: String,
    /// Basename of the file within `images/<sha256>/`.
    pub file: String,
    /// `qcow2` or `raw`.
    pub format: String,
    /// OS version, e.g. `10.2`.
    pub version: String,
    /// `x86_64` or `aarch64`.
    pub arch: String,
    pub imported: String,
}

impl ImageFile {
    /// E.g. `RHEL 10.2 (aarch64)`.
    pub fn default_description(&self) -> String {
        format!("RHEL {} ({})", self.version, self.arch)
    }

    pub fn path(&self, dirs: &Dirs) -> PathBuf {
        dirs.images().join(&self.sha256).join(&self.file)
    }
}

/// What can be told from an image's basename.
#[derive(Debug, PartialEq, Eq)]
pub struct ImageInfo {
    pub os: &'static str,
    pub version: String,
    pub arch: String,
    pub format: String,
}

/// Parse a Red Hat KVM guest image name, e.g. `rhel-10.2-aarch64-kvm.qcow2`.
pub fn parse_basename(basename: &str) -> Result<ImageInfo> {
    let explain = || {
        format!(
            "Can't tell the image type from '{basename}'; expected a RHEL KVM guest image \
             named like rhel-10.2-aarch64-kvm.qcow2"
        )
    };
    let (stem, format) = if let Some(stem) = basename.strip_suffix(".qcow2") {
        (stem, "qcow2")
    } else if let Some(stem) = basename.strip_suffix(".raw") {
        (stem, "raw")
    } else {
        bail!(explain());
    };
    let mut parts = stem.strip_prefix("rhel-").with_context(explain)?.split('-');
    let version = parts.next().unwrap_or_default();
    let arch = parts.next().unwrap_or_default();
    let valid_version = version
        .split_once('.')
        .is_some_and(|(a, b)| is_digits(a) && is_digits(b));
    if !valid_version || !["x86_64", "aarch64"].contains(&arch) {
        bail!(explain());
    }
    Ok(ImageInfo {
        os: "rhel",
        version: version.into(),
        arch: arch.into(),
        format: format.into(),
    })
}

fn is_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

pub fn is_valid_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes
        .next()
        .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'.')
}

fn pointer_path(dirs: &Dirs, name: &str) -> PathBuf {
    dirs.images().join(format!("{name}.json"))
}

/// The file `name` currently points to, if it has been imported.
pub fn current_file(dirs: &Dirs, name: &str) -> Result<Option<ImageFile>> {
    read_json(&pointer_path(dirs, name))
}

fn sha256_file(path: &Path) -> Result<String> {
    let mut file = File::open(path).with_context(|| format!("Can't open {}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0; 1 << 20];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

fn set_readonly(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o444))?;
    Ok(())
}

/// Store `src` in `images/<sha256>/`, moving it if `take`.
fn store(dirs: &Dirs, src: &Path, take: bool) -> Result<ImageFile> {
    let basename = src
        .file_name()
        .and_then(|n| n.to_str())
        .with_context(|| format!("Bad file name: {}", src.display()))?
        .to_string();
    let info = parse_basename(&basename)?;
    let host_arch = std::env::consts::ARCH;
    if info.arch != host_arch {
        bail!(
            "{basename} is an {} image, but this machine is {host_arch}",
            info.arch
        );
    }
    if !src.is_file() {
        bail!("{} is not a file", src.display());
    }

    eprintln!("Checksumming {}...", src.display());
    let sha256 = sha256_file(src)?;
    let image = ImageFile {
        sha256,
        file: basename,
        format: info.format,
        version: info.version,
        arch: info.arch,
        imported: now(),
    };
    let dest = image.path(dirs);
    if dest.exists() {
        eprintln!("Already have {}", dest.display());
        return Ok(image);
    }
    let dir = dest.parent().unwrap();
    fs::create_dir_all(dir).with_context(|| format!("Can't create {}", dir.display()))?;

    if take {
        match fs::rename(src, &dest) {
            Ok(()) => {
                set_readonly(&dest)?;
                return Ok(image);
            }
            Err(e) if e.kind() == io::ErrorKind::CrossesDevices => {}
            Err(e) => return Err(e).with_context(|| format!("Can't move {}", src.display())),
        }
    }
    eprintln!("Copying to {}...", dest.display());
    let tmp = tempfile::NamedTempFile::new_in(dirs.images())?;
    // std::fs::copy clones the file when the filesystem supports it.
    fs::copy(src, tmp.path()).with_context(|| format!("Can't copy {}", src.display()))?;
    tmp.persist(&dest)?;
    set_readonly(&dest)?;
    if take {
        fs::remove_file(src).with_context(|| format!("Can't remove {}", src.display()))?;
    }
    Ok(image)
}

pub fn import(
    dirs: &Dirs,
    name: &str,
    description: Option<&str>,
    src: &Path,
    take: bool,
) -> Result<()> {
    if !is_valid_name(name) {
        bail!(
            "Invalid image name '{name}': use lowercase letters, digits, '-' and '.', \
             starting with a letter or digit"
        );
    }
    let mut config = Config::load(dirs)?;
    if config.vmimage(name).is_some() {
        bail!("Image '{name}' already exists; use 'mbox vmimage update' to replace its file");
    }
    let image = store(dirs, src, take)?;
    write_json(&pointer_path(dirs, name), &image)?;
    config.set_vmimage(
        name,
        &VmImageConfig {
            description: description
                .map(str::to_string)
                .unwrap_or_else(|| image.default_description()),
            os: "rhel".into(),
        },
    );
    config.save()?;
    eprintln!("Imported image '{name}'");
    prune(dirs, &config)
}

pub fn update(dirs: &Dirs, name: &str, src: &Path, take: bool) -> Result<()> {
    let config = Config::load(dirs)?;
    if config.vmimage(name).is_none() {
        bail!("No image '{name}'; use 'mbox vmimage import' to add it");
    }
    let image = store(dirs, src, take)?;
    if current_file(dirs, name)?.is_some_and(|old| old.sha256 == image.sha256) {
        eprintln!("Image '{name}' is already up to date");
    } else {
        write_json(&pointer_path(dirs, name), &image)?;
        eprintln!("Updated image '{name}'");
    }
    prune(dirs, &config)
}

pub fn delete(dirs: &Dirs, name: &str) -> Result<()> {
    let mut config = Config::load(dirs)?;
    if !config.remove_vmimage(name) {
        bail!("No image '{name}'");
    }
    config.save()?;
    eprintln!("Deleted image '{name}'");
    prune(dirs, &config)
}

pub fn list(dirs: &Dirs) -> Result<()> {
    let config = Config::load(dirs)?;
    let vms = vm::records(dirs)?;
    let mut rows = vec![[
        "NAME".to_string(),
        "DESCRIPTION".into(),
        "FILE".into(),
        "VMS".into(),
    ]];
    for name in config.vmimage_names() {
        let description = config.vmimage(&name).unwrap_or_else(|| VmImageConfig {
            description: String::new(),
            os: String::new(),
        });
        let file = match current_file(dirs, &name)? {
            Some(f) => f.file,
            None => "(not imported)".into(),
        };
        let count = vms.iter().filter(|v| v.image_name == name).count();
        rows.push([name, description.description, file, count.to_string()]);
    }
    if rows.len() == 1 {
        eprintln!("No VM images; add one with 'mbox vmimage import'");
        return Ok(());
    }
    crate::list::print_table(&rows);
    Ok(())
}

fn is_sha256(name: &str) -> bool {
    name.len() == 64 && name.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Remove image pointers with no configuration, and image data that
/// nothing (image pointer or VM) refers to.
pub fn prune(dirs: &Dirs, config: &Config) -> Result<()> {
    let images = dirs.images();
    let entries = match fs::read_dir(&images) {
        Ok(entries) => entries.collect::<io::Result<Vec<_>>>()?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e).with_context(|| format!("Can't read {}", images.display())),
    };
    let configured: HashSet<String> = config.vmimage_names().into_iter().collect();
    let mut referenced: HashSet<String> = vm::records(dirs)?
        .into_iter()
        .map(|v| v.image.sha256)
        .collect();

    for entry in &entries {
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str().and_then(|n| n.strip_suffix(".json")) else {
            continue;
        };
        if configured.contains(name) {
            if let Some(image) = current_file(dirs, name)? {
                referenced.insert(image.sha256);
            }
        } else {
            fs::remove_file(entry.path())?;
        }
    }

    for entry in &entries {
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str() else {
            continue;
        };
        if is_sha256(name) && !referenced.contains(name) && entry.path().is_dir() {
            eprintln!("Removing unused image data {}", entry.path().display());
            fs::remove_dir_all(entry.path())?;
        }
    }
    Ok(())
}

/// Where the raw version of `image` is (or will be).
fn raw_target(dirs: &Dirs, image: &ImageFile) -> PathBuf {
    let path = image.path(dirs);
    if image.format == "raw" {
        return path;
    }
    let stem = image.file.strip_suffix(".qcow2").unwrap_or(&image.file);
    path.with_file_name(format!("{stem}.raw"))
}

/// Whether [`raw_path`] has nothing to convert.
pub fn raw_path_exists(dirs: &Dirs, image: &ImageFile) -> bool {
    raw_target(dirs, image).exists()
}

/// The size of the disk `image` holds, in bytes.
pub fn virtual_size(dirs: &Dirs, image: &ImageFile) -> Result<u64> {
    let raw = raw_target(dirs, image);
    if raw.exists() {
        return Ok(fs::metadata(&raw)?.len());
    }
    let qemu_img = crate::exec::find_exe("qemu-img")
        .context("qemu-img is needed to read images (brew install qemu)")?;
    let out = crate::exec::run(&crate::argv![
        qemu_img,
        "info",
        "--output=json",
        "-f",
        &image.format,
        image.path(dirs)
    ])?;
    let info: serde_json::Value = serde_json::from_str(&out).context("Bad qemu-img info output")?;
    info["virtual-size"]
        .as_u64()
        .context("No virtual-size in qemu-img info output")
}

/// A raw version of `image`, converting from qcow2 the first time.
pub fn raw_path(dirs: &Dirs, image: &ImageFile) -> Result<PathBuf> {
    let path = image.path(dirs);
    let raw = raw_target(dirs, image);
    if raw.exists() {
        return Ok(raw);
    }
    let qemu_img = crate::exec::find_exe("qemu-img")
        .context("qemu-img is needed to convert images to raw (brew install qemu)")?;
    let tmp = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
    crate::exec::run(&crate::argv![
        qemu_img,
        "convert",
        "-f",
        "qcow2",
        "-O",
        "raw",
        &path,
        tmp.path()
    ])?;
    tmp.persist(&raw)?;
    set_readonly(&raw)?;
    Ok(raw)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::test_dirs;

    #[test]
    fn basenames() {
        assert_eq!(
            parse_basename("rhel-10.2-aarch64-kvm.qcow2").unwrap(),
            ImageInfo {
                os: "rhel",
                version: "10.2".into(),
                arch: "aarch64".into(),
                format: "qcow2".into()
            }
        );
        let raw = parse_basename("rhel-9.8-x86_64.raw").unwrap();
        assert_eq!((raw.version.as_str(), raw.format.as_str()), ("9.8", "raw"));
        for bad in [
            "rhel-10-aarch64-kvm.qcow2",
            "rhel-10.2-ppc64le-kvm.qcow2",
            "Fedora-Cloud-Base-43.aarch64.qcow2",
            "rhel-10.2-aarch64-kvm.img",
        ] {
            assert!(parse_basename(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn names() {
        assert!(is_valid_name("rhel-10.2"));
        assert!(!is_valid_name("-x"));
        assert!(!is_valid_name("RHEL"));
        assert!(!is_valid_name(""));
    }

    fn fake_image(dir: &Path, version: &str) -> PathBuf {
        let path = dir.join(format!(
            "rhel-{version}-{}-kvm.qcow2",
            std::env::consts::ARCH
        ));
        fs::write(&path, version).unwrap();
        path
    }

    fn data_dirs(dirs: &Dirs) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dirs.images())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| is_sha256(n))
            .collect();
        names.sort();
        names
    }

    #[test]
    fn import_update_delete() {
        let (tmp, dirs) = test_dirs();
        let src = fake_image(tmp.path(), "10.1");
        import(&dirs, "rhel-10", Some("RHEL 10"), &src, false).unwrap();
        assert!(src.exists());
        assert!(import(&dirs, "rhel-10", None, &src, false).is_err());
        let first = current_file(&dirs, "rhel-10").unwrap().unwrap();
        assert_eq!(first.version, "10.1");
        assert_eq!(fs::read_to_string(first.path(&dirs)).unwrap(), "10.1");
        assert_eq!(
            Config::load(&dirs)
                .unwrap()
                .vmimage("rhel-10")
                .unwrap()
                .description,
            "RHEL 10"
        );

        // A VM created from the first file keeps it alive across an update.
        vm::tests::write_record(&dirs, "keep", "rhel-10", &first);
        let src2 = fake_image(tmp.path(), "10.2");
        update(&dirs, "rhel-10", &src2, true).unwrap();
        assert!(!src2.exists());
        let second = current_file(&dirs, "rhel-10").unwrap().unwrap();
        assert_eq!(second.version, "10.2");
        assert_eq!(data_dirs(&dirs).len(), 2);

        // Deleting the image leaves only the VM's data.
        delete(&dirs, "rhel-10").unwrap();
        assert!(current_file(&dirs, "rhel-10").unwrap().is_none());
        assert_eq!(data_dirs(&dirs), [first.sha256]);

        fs::remove_dir_all(dirs.vm("keep")).unwrap();
        prune(&dirs, &Config::load(&dirs).unwrap()).unwrap();
        assert!(data_dirs(&dirs).is_empty());
    }

    #[test]
    fn prune_unconfigured_pointer() {
        let (tmp, dirs) = test_dirs();
        import(&dirs, "a", None, &fake_image(tmp.path(), "9.8"), false).unwrap();
        // Removing the config entry by hand counts as deleting the image.
        let mut config = Config::load(&dirs).unwrap();
        let expected = format!("RHEL 9.8 ({})", std::env::consts::ARCH);
        assert_eq!(config.vmimage("a").unwrap().description, expected);
        config.remove_vmimage("a");
        prune(&dirs, &config).unwrap();
        assert!(current_file(&dirs, "a").unwrap().is_none());
        assert!(data_dirs(&dirs).is_empty());
    }
}
