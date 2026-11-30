//! The qemu backend: experimental on macOS (`vm.backend = "qemu"` in
//! multibox.toml), and the planned backend for Linux.
//!
//! What's specific to qemu, rather than to the platform: qcow2 overlays
//! backed by the image (no raw conversion or APFS clone; qemu's qcow2 is
//! safe against being killed), edk2 firmware, `-netdev stream` given the
//! network socket as an fd, a virtio console for `hvc0`, and QMP
//! (`system_powerdown`) for shutdown. Unlike krunkit, a reboot inside the
//! guest reboots it.
//!
//! What's specific to the platform is only the accelerator (`hvf` on
//! macOS, `kvm` on Linux) and where the firmware is installed; see
//! [`accel`] and [`firmware`].

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};

use super::machine::{NET_FD, SERIAL_LOG, Spec, Stopper, VmCommand};
use super::{ISO, VmRecord};
use crate::argv;
use crate::exec::{echo, find_exe, run};
use crate::paths::Dirs;
use crate::vmimage::ImageFile;

const DISK: &str = "disk.qcow2";
const QMP_SOCKET: &str = "qmp.sock";

/// The qemu system emulator for this machine's architecture.
pub const QEMU: &str = if cfg!(target_arch = "aarch64") {
    "qemu-system-aarch64"
} else {
    "qemu-system-x86_64"
};

/// The hardware accelerator for this platform.
fn accel() -> &'static str {
    if cfg!(target_os = "macos") {
        "hvf"
    } else {
        "kvm"
    }
}

/// The machine type for this architecture and platform.
///
/// On aarch64 under KVM, the GIC has to be one the host can emulate:
/// qemu's default is GICv2, which KVM nested on Apple silicon doesn't
/// have (the guest stalls at once), so take the best there is. And
/// without the ITS (MSIs), since nested there a guest with it hangs as it
/// probes PCI devices; virtio-pci falls back to INTx.
fn machine() -> &'static str {
    if cfg!(not(target_arch = "aarch64")) {
        "q35"
    } else if cfg!(target_os = "macos") {
        "virt"
    } else {
        "virt,gic-version=max,its=off"
    }
}

/// The edk2 (UEFI) firmware: qemu's own copy next to the binary (Homebrew
/// installs it in `<prefix>/share/qemu`), else the distribution's. Fedora's
/// `QEMU_EFI.fd` is a debug build that floods the console and boots
/// slowly, so its `QEMU_EFI.silent.fd` comes first.
fn firmware(qemu: &Path) -> Result<PathBuf> {
    let name = if cfg!(target_arch = "aarch64") {
        "edk2-aarch64-code.fd"
    } else {
        "edk2-x86_64-code.fd"
    };
    let mut candidates = vec![];
    if let Some(prefix) = qemu.parent().and_then(Path::parent) {
        candidates.push(prefix.join("share/qemu").join(name));
    }
    candidates.push(Path::new("/usr/share/qemu").join(name));
    if cfg!(target_arch = "aarch64") {
        candidates.push("/usr/share/edk2/aarch64/QEMU_EFI.silent.fd".into());
        candidates.push("/usr/share/edk2/aarch64/QEMU_EFI.fd".into());
    } else {
        candidates.push("/usr/share/edk2/ovmf/OVMF_CODE.fd".into());
    }
    candidates
        .into_iter()
        .find(|p| p.exists())
        .with_context(|| {
            format!(
                "Can't find the edk2 firmware ({name}) for {}",
                qemu.display()
            )
        })
}

/// How to install qemu on this platform, for error messages.
const INSTALL_HINT: &str = if cfg!(target_os = "macos") {
    "brew install qemu"
} else if cfg!(target_arch = "aarch64") {
    "on Fedora: dnf install qemu-system-aarch64-core edk2-aarch64 qemu-img"
} else {
    "on Fedora: dnf install qemu-system-x86-core edk2-ovmf qemu-img"
};

pub fn check_prerequisites() -> Result<()> {
    let qemu = find_exe(QEMU).with_context(|| format!("{QEMU} is required ({INSTALL_HINT})"))?;
    firmware(&qemu).with_context(|| format!("Install it with: {INSTALL_HINT}"))?;
    find_exe("qemu-img").with_context(|| format!("qemu-img is required ({INSTALL_HINT})"))?;
    if cfg!(target_os = "linux") {
        std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open("/dev/kvm")
            .context("qemu VMs need KVM, but /dev/kvm can't be opened")?;
    }
    Ok(())
}

/// Create the VM's disk: a qcow2 overlay on the image, which stays
/// read-only; `size` bytes if given (at least the image's size).
pub fn create_disk(
    dirs: &Dirs,
    rec: &VmRecord,
    image: &ImageFile,
    size: Option<u64>,
) -> Result<()> {
    let mut args = argv![
        find_exe("qemu-img")?,
        "create",
        "-q",
        "-f",
        "qcow2",
        "-F",
        &image.format,
        "-b",
        image.path(dirs),
        rec.dir(dirs).join(DISK),
    ];
    if let Some(size) = size {
        args.push(size.to_string().into());
    }
    echo(&args);
    run(&args)?;
    Ok(())
}

pub fn command(spec: &Spec) -> Result<VmCommand> {
    let qemu = find_exe(QEMU)?;
    let qmp = spec.runtime.join(QMP_SOCKET);
    match std::fs::remove_file(&qmp) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            return Err(e).with_context(|| format!("Can't remove {}", qmp.display()));
        }
        _ => {}
    }
    let mut args = argv![
        &qemu,
        "-machine",
        machine(),
        "-accel",
        accel(),
        "-cpu",
        "host",
        "-smp",
        spec.cpus.to_string(),
        "-m",
        spec.memory_mib.to_string(),
        // No default devices (serial, monitor, display...).
        "-nodefaults",
        "-display",
        "none",
        "-bios",
        firmware(&qemu)?,
        "-drive",
        format!("file={},if=virtio,format=qcow2", spec.path(DISK)),
    ];
    if spec.attach_iso {
        args.extend(argv![
            "-drive",
            format!("file={},if=virtio,format=raw,readonly=on", spec.path(ISO))
        ]);
    }
    for (n, disk) in spec.attached.iter().enumerate() {
        let id = format!("attached{n}");
        let mut device = format!("virtio-blk-pci,drive={id}");
        if let Some(serial) = &disk.serial {
            device.push_str(&format!(",serial={serial}"));
        }
        args.extend(argv![
            "-drive",
            format!(
                "if=none,id={id},file={},format=raw,readonly=on",
                disk.path.display()
            ),
            "-device",
            device,
            "-smbios",
            // qemu's option syntax doubles commas.
            format!("type=11,value={}", disk.oem_string.replace(',', ",,")),
        ]);
    }
    args.extend(argv![
        "-netdev",
        format!("stream,id=net0,server=off,addr.type=fd,addr.str={NET_FD}"),
        "-device",
        format!("virtio-net-pci,netdev=net0,mac={}", spec.mac),
        "-device",
        "virtio-rng-pci",
        // The guest's hvc0.
        "-chardev",
        format!("file,id=console,path={}", spec.path(SERIAL_LOG)),
        "-device",
        "virtio-serial-pci",
        "-device",
        "virtconsole,chardev=console",
        "-qmp",
        format!("unix:{},server=on,wait=off", qmp.display()),
    ]);
    Ok(VmCommand {
        args,
        stopper: Stopper::Qemu { qmp },
    })
}

/// Ask the guest to shut down by pressing the (ACPI) power button, through
/// QMP; qemu exits once the guest has powered off.
pub fn request_stop(qmp: &Path) -> Result<()> {
    let stream =
        UnixStream::connect(qmp).with_context(|| format!("Can't connect to {}", qmp.display()))?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut writer = stream.try_clone()?;
    let mut reader = BufReader::new(stream);
    let mut read_reply = || -> Result<serde_json::Value> {
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line)? == 0 {
                bail!("QMP connection closed");
            }
            let msg: serde_json::Value = serde_json::from_str(&line)?;
            // Skip asynchronous events.
            if msg.get("event").is_none() {
                return Ok(msg);
            }
        }
    };
    read_reply()?; // the greeting
    for cmd in ["qmp_capabilities", "system_powerdown"] {
        writer.write_all(format!("{{\"execute\":\"{cmd}\"}}\n").as_bytes())?;
        let reply = read_reply()?;
        if let Some(err) = reply.get("error") {
            bail!("QMP {cmd} failed: {err}");
        }
    }
    Ok(())
}
