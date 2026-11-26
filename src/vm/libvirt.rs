//! Linux backend: libvirt (qemu:///system), driven through virsh and
//! virt-install.

use std::collections::HashSet;
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result};

use super::{ISO, VmRecord, VmState};
use crate::argv;
use crate::exec::{Argv, echo, find_exe, run, run_visible};
use crate::paths::Dirs;

const URI: &str = "qemu:///system";
const DISK: &str = "disk.qcow2";
const DISK_SIZE: &str = "16G";

fn virsh(args: &[&str]) -> Result<Argv> {
    let mut argv = argv![find_exe("virsh")?, "-c", URI];
    argv.extend(args.iter().map(Into::into));
    Ok(argv)
}

fn domain(rec: &VmRecord) -> String {
    format!("mbox-{}", rec.slug)
}

pub fn check_prerequisites() -> Result<()> {
    for tool in ["virsh", "virt-install", "qemu-img", "xorriso"] {
        find_exe(tool).with_context(|| format!("{tool} is required"))?;
    }
    run(&virsh(&["list"])?).context(
        "Can't connect to libvirtd; make sure it is running and you have permission \
         (try: virsh -c qemu:///system list)",
    )?;
    Ok(())
}

/// Short IDs from `osinfo-query os --fields short-id`.
fn parse_osinfo(output: &str) -> HashSet<String> {
    output
        .lines()
        .skip(2) // header and separator
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect()
}

fn pick_os_variant(known: &HashSet<String>, version: &str) -> String {
    let major = version.split('.').next().unwrap_or(version);
    [format!("rhel{version}"), format!("rhel{major}-unknown")]
        .into_iter()
        .find(|v| known.contains(v))
        .unwrap_or_else(|| "rhel-unknown".into())
}

fn os_variant(version: &str) -> String {
    let known = find_exe("osinfo-query")
        .and_then(|q| run(&argv![q, "os", "--fields", "short-id"]))
        .map(|out| parse_osinfo(&out))
        .unwrap_or_default();
    pick_os_variant(&known, version)
}

pub fn create(dirs: &Dirs, rec: &VmRecord, base: &Path) -> Result<()> {
    let dir = rec.dir(dirs);
    let disk = dir.join(DISK);
    let qemu_img = argv![
        find_exe("qemu-img")?,
        "create",
        "-f",
        "qcow2",
        "-F",
        &rec.image.format,
        "-b",
        base,
        &disk,
        DISK_SIZE
    ];
    echo(&qemu_img);
    run(&qemu_img)?;

    let variant = os_variant(&rec.image.version);
    let install = argv![
        find_exe("virt-install")?,
        "--connect",
        URI,
        "--name",
        domain(rec),
        "--memory",
        "4096",
        "--vcpus",
        "2",
        "--disk",
        format!("path={},format=qcow2", disk.display()),
        "--disk",
        format!("path={},device=cdrom", dir.join(ISO).display()),
        "--network",
        "network=default",
        "--os-variant",
        variant,
        "--import",
        "--noautoconsole",
    ];
    echo(&install);
    run_visible(&install)?;
    // virt-install --import normally starts the domain already.
    let _ = run(&virsh(&["start", &domain(rec)])?);
    Ok(())
}

pub fn state(rec: &VmRecord) -> Result<VmState> {
    Ok(match run(&virsh(&["domstate", &domain(rec)])?) {
        Ok(out) => match out.trim() {
            "running" => VmState::Running,
            "shut off" => VmState::Stopped,
            other => VmState::Other(other.into()),
        },
        Err(_) => VmState::Other("missing from libvirt".into()),
    })
}

/// The first IPv4 address in `virsh domifaddr` output.
fn parse_domifaddr(output: &str) -> Option<String> {
    output.lines().find_map(|line| {
        let fields: Vec<&str> = line.split_whitespace().collect();
        (fields.len() >= 4 && fields[2] == "ipv4")
            .then(|| fields[3].split('/').next().unwrap().to_string())
    })
}

pub fn ip(rec: &VmRecord) -> Result<Option<String>> {
    Ok(
        run(&virsh(&["domifaddr", &domain(rec), "--source", "lease"])?)
            .ok()
            .and_then(|out| parse_domifaddr(&out)),
    )
}

/// A connection to `port` at the VM's address. Ok(Err) for errors that are
/// expected while the VM is booting.
pub fn connect(rec: &VmRecord, port: u16) -> Result<std::result::Result<TcpStream, String>> {
    let Some(ip) = ip(rec)? else {
        return Ok(Err("no IP address yet".into()));
    };
    let addr: IpAddr = ip
        .parse()
        .with_context(|| format!("Bad IP address '{ip}' for VM '{}'", rec.slug))?;
    match TcpStream::connect_timeout(&SocketAddr::new(addr, port), Duration::from_secs(5)) {
        Ok(stream) => {
            stream.set_nodelay(true)?;
            Ok(Ok(stream))
        }
        Err(e) => Ok(Err(format!("{ip}:{port}: {e}"))),
    }
}

pub fn restart(rec: &VmRecord) -> Result<()> {
    if state(rec)? != VmState::Running {
        return start(rec);
    }
    run(&virsh(&["reboot", &domain(rec)])?)?;
    eprintln!("Reboot of VM '{}' requested", rec.slug);
    Ok(())
}

pub fn start(rec: &VmRecord) -> Result<()> {
    if state(rec)? == VmState::Running {
        eprintln!("VM '{}' is already running", rec.slug);
        return Ok(());
    }
    run(&virsh(&["start", &domain(rec)])?)?;
    eprintln!("Started VM '{}'", rec.slug);
    Ok(())
}

pub fn stop(rec: &VmRecord) -> Result<()> {
    if state(rec)? != VmState::Running {
        eprintln!("VM '{}' is not running", rec.slug);
        return Ok(());
    }
    run(&virsh(&["shutdown", &domain(rec)])?)?;
    eprintln!("Shutdown of VM '{}' requested", rec.slug);
    Ok(())
}

/// Remove the domain from libvirt; the disks are in the VM directory,
/// which the caller removes.
pub fn delete(rec: &VmRecord) -> Result<()> {
    match state(rec)? {
        VmState::Other(s) if s == "missing from libvirt" => return Ok(()),
        VmState::Running => {
            let _ = run(&virsh(&["destroy", &domain(rec)])?);
        }
        _ => {}
    }
    run(&virsh(&["undefine", "--nvram", &domain(rec)])?)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn os_variants() {
        let out = " Short ID\n----------\n rhel9.4\n rhel9-unknown\n rhel10-unknown\n\n";
        let known = parse_osinfo(out);
        assert_eq!(pick_os_variant(&known, "9.4"), "rhel9.4");
        assert_eq!(pick_os_variant(&known, "10.2"), "rhel10-unknown");
        assert_eq!(pick_os_variant(&known, "11.0"), "rhel-unknown");
    }

    #[test]
    fn domifaddr() {
        let out = " Name       MAC address          Protocol     Address
-------------------------------------------------------------------------------
 vnet3      52:54:00:12:34:56    ipv6         fe80::1/64
 vnet3      52:54:00:12:34:56    ipv4         192.168.122.57/24
";
        assert_eq!(parse_domifaddr(out).as_deref(), Some("192.168.122.57"));
        assert_eq!(parse_domifaddr(""), None);
    }
}
