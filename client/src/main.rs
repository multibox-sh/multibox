//! `mbox` inside a sandbox: creates and manages the sandbox's own VMs
//! through the mbox daemon on the host.
//!
//! The sandbox's environment has the daemon's address and the sandbox's
//! token (`MBOX_DAEMON_ADDR`, `MBOX_DAEMON_TOKEN`), set by `mbox sandbox
//! create`. This is built inside the sandbox image from sources embedded
//! in the host's mbox, so it only depends on a few small crates, and it
//! shares the protocol definitions with the daemon.

#[allow(dead_code)]
#[path = "../../src/daemon/protocol.rs"]
mod protocol;

mod net;

/// Log a line with a timestamp (to the agent's log file).
#[macro_export]
macro_rules! log {
    ($($arg:tt)*) => {{
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        eprintln!("{secs} {}", format_args!($($arg)*))
    }};
}

use std::io::{self, BufReader, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::path::PathBuf;
use std::process::Command;

use anyhow::{Context, Result, anyhow, bail};
use clap::{Args, Parser, Subcommand};
use serde::de::DeserializeOwned;

use protocol::{
    Created, Envelope, ImageSummary, PROTOCOL_VERSION, REPLY_TIMEOUT, Reply, Request, VmInfo,
    VmOptions, build_id, parse_size_mib, read_line, write_line, write_token,
};

const ADDR_ENV: &str = "MBOX_DAEMON_ADDR";
const TOKEN_ENV: &str = "MBOX_DAEMON_TOKEN";
const DOMAIN: &str = "mbox.test";

#[derive(Parser)]
#[command(name = "mbox", about = "Manage this sandbox's VMs", version)]
struct Cli {
    #[command(subcommand)]
    command: Top,
}

#[derive(Subcommand)]
enum Top {
    /// Manage this sandbox's virtual machines
    #[command(subcommand)]
    Vm(VmCommand),
    /// The images VMs can be created from (set up by the user on the host)
    #[command(subcommand)]
    Vmimage(VmimageCommand),
}

#[derive(Subcommand)]
enum VmimageCommand {
    /// List images
    List,
}

#[derive(Subcommand)]
enum VmCommand {
    /// List VMs
    List,
    /// Create and start a new VM (then: ssh <name>.mbox.test)
    Create {
        /// Image to create the VM from, e.g. rhel-10.2
        #[arg(short, long)]
        image: String,
        #[command(flatten)]
        resources: ResourceArgs,
        /// Disk size, e.g. 40G (a plain number is GiB) [default: the image's size]
        #[arg(long, value_parser = parse_disk_size)]
        disk_size: Option<u64>,
        /// Let the VM run VMs of its own (/dev/kvm), if the host supports it
        #[arg(long)]
        nested: bool,
        /// Experimental: attach an image as an extra disk, for multibox in the
        /// VM to import with 'vmimage import-attached' (repeatable)
        #[arg(long, value_name = "IMAGE")]
        attach_image: Vec<String>,
        /// Name of the VM (also its hostname)
        name: String,
    },
    /// Change a VM's memory or CPUs (from its next start)
    Set {
        #[command(flatten)]
        resources: ResourceArgs,
        /// Restart the VM now if it's running
        #[arg(long)]
        restart: bool,
        name: String,
    },
    /// Start a stopped VM
    Start { name: String },
    /// Stop a running VM
    Stop { name: String },
    /// Stop a VM and start it again (a reboot inside the guest may stop it
    /// instead; restart from here)
    Restart { name: String },
    /// Delete a VM and its disk
    Delete { name: String },
    /// Connect stdin/stdout to a VM's ssh port, starting the VM if needed
    /// (the ssh ProxyCommand for *.mbox.test)
    SshProxy {
        /// <name>.mbox.test, or just <name>
        hostname: String,
        #[arg(default_value_t = 22)]
        port: u16,
    },
    /// Run the network agent, which networks this sandbox's VMs (started
    /// in the background by the other commands)
    #[command(hide = true)]
    NetAgent,
}

#[derive(Args)]
struct ResourceArgs {
    /// Memory, e.g. 8G or 6144M (a plain number is MiB) [create default: 4G]
    #[arg(short, long, value_parser = parse_memory)]
    memory: Option<u64>,
    /// Number of virtual CPUs [create default: 2]
    #[arg(long)]
    cpus: Option<u32>,
}

fn parse_memory(s: &str) -> Result<u64, String> {
    parse_size_mib(s, 'M').map_err(|e| e.to_string())
}

fn parse_disk_size(s: &str) -> Result<u64, String> {
    parse_size_mib(s, 'G').map_err(|e| e.to_string())
}

fn main() {
    let cli = Cli::parse();
    let result = match cli.command {
        Top::Vm(cmd) => run(cmd),
        Top::Vmimage(VmimageCommand::List) => list_images(),
    };
    if let Err(e) = result {
        eprintln!("mbox: {e:#}");
        std::process::exit(1);
    }
}

fn run(cmd: VmCommand) -> Result<()> {
    // VMs get their network from the agent, so have it running whenever
    // VMs may be.
    if !matches!(
        cmd,
        VmCommand::Stop { .. }
            | VmCommand::Delete { .. }
            | VmCommand::Set { restart: false, .. }
            | VmCommand::NetAgent
    ) {
        net::ensure_agent()?;
    }
    match cmd {
        VmCommand::NetAgent => net::agent(),
        VmCommand::List => list(),
        VmCommand::Create {
            image,
            resources,
            disk_size,
            nested,
            attach_image,
            name,
        } => {
            let ssh_key = ssh_public_key()?;
            let created: Created = request(Request::Create {
                image,
                slug: name,
                ssh_key,
                options: VmOptions {
                    memory_mib: resources.memory,
                    cpus: resources.cpus,
                    disk_mib: disk_size,
                    nested,
                    attach_images: attach_image,
                },
            })?;
            println!("ssh {}", created.hostname);
            Ok(())
        }
        VmCommand::Set {
            resources,
            restart,
            name,
        } => {
            if resources.memory.is_none() && resources.cpus.is_none() {
                bail!("Nothing to change; give --memory or --cpus");
            }
            let running: bool = request(Request::Set {
                slug: name.clone(),
                memory_mib: resources.memory,
                cpus: resources.cpus,
            })?;
            if running && restart {
                request::<()>(Request::Restart { slug: name })?;
            }
            Ok(())
        }
        VmCommand::Start { name } => request(Request::Start { slug: name }),
        VmCommand::Stop { name } => request(Request::Stop { slug: name }),
        VmCommand::Restart { name } => request(Request::Restart { slug: name }),
        VmCommand::Delete { name } => request(Request::Delete { slug: name }),
        VmCommand::SshProxy { hostname, port } => ssh_proxy(&hostname, port),
    }
}

fn list_images() -> Result<()> {
    let images: Vec<ImageSummary> = request(Request::ListImages)?;
    if images.is_empty() {
        eprintln!("No VM images; ask the user to import one on the host");
        return Ok(());
    }
    let rows: Vec<[String; 5]> = std::iter::once([
        "NAME".into(),
        "OS".into(),
        "VERSION".into(),
        "ARCH".into(),
        "DESCRIPTION".into(),
    ])
    .chain(
        images
            .into_iter()
            .map(|i| [i.name, i.os, i.version, i.arch, i.description]),
    )
    .collect();
    print_rows(&rows);
    Ok(())
}

/// Print rows as columns, the last one unpadded.
fn print_rows<const N: usize>(rows: &[[String; N]]) {
    let widths: Vec<usize> = (0..N)
        .map(|i| rows.iter().map(|r| r[i].len()).max().unwrap_or(0))
        .collect();
    for row in rows {
        let line: Vec<String> = row
            .iter()
            .zip(&widths)
            .map(|(cell, w)| format!("{cell:<w$}"))
            .collect();
        println!("{}", line.join("  ").trim_end());
    }
}

fn list() -> Result<()> {
    let vms: Vec<VmInfo> = request(Request::List)?;
    if vms.is_empty() {
        eprintln!("No VMs");
        return Ok(());
    }
    let rows: Vec<[String; 3]> = std::iter::once(["NAME".into(), "STATE".into(), "ADDRESS".into()])
        .chain(
            vms.into_iter()
                .map(|v| [v.slug, v.state, v.address.unwrap_or_default()]),
        )
        .collect();
    let width = |i: usize| rows.iter().map(|r| r[i].len()).max().unwrap_or(0);
    let (w0, w1) = (width(0), width(1));
    for [a, b, c] in &rows {
        println!("{}", format!("{a:<w0$}  {b:<w1$}  {c}").trim_end());
    }
    Ok(())
}

fn connect() -> Result<TcpStream> {
    let get = |name| std::env::var(name).ok().filter(|v| !v.is_empty());
    let (Some(addr), Some(token)) = (get(ADDR_ENV), get(TOKEN_ENV)) else {
        bail!(
            "{ADDR_ENV} and {TOKEN_ENV} aren't set; this sandbox wasn't created \
             with access to VMs"
        );
    };
    let mut stream = TcpStream::connect(&addr)
        .with_context(|| format!("Can't connect to the mbox daemon at {addr}"))?;
    stream.set_nodelay(true)?;
    write_token(&mut stream, &token)?;
    Ok(stream)
}

/// Send `request` and read replies up to the final one, printing progress
/// if `show` is set. The reader may hold the start of a stream.
pub(crate) fn exchange(
    request: Request,
    show: bool,
) -> Result<(serde_json::Value, BufReader<TcpStream>)> {
    let stream = connect()?;
    write_line(
        &mut stream.try_clone()?,
        &Envelope {
            protocol: PROTOCOL_VERSION,
            build: build_id(),
            request,
        },
    )?;
    // Through OpenShell, connecting succeeds even if the daemon isn't
    // running; then either nothing comes back, or the connection closes.
    // The daemon sends keepalives while it works, so silence means it's
    // not there.
    stream.set_read_timeout(Some(REPLY_TIMEOUT))?;
    let not_running = || {
        anyhow!(
            "The mbox daemon on the host isn't responding; it may not be running. \
             (The user can start it on the host with 'mbox daemon run'.)"
        )
    };
    let mut reader = BufReader::new(stream);
    loop {
        let reply = match read_line::<Reply>(&mut reader) {
            Ok(reply) => reply,
            Err(e) if is_timeout(&e) => return Err(not_running()),
            Err(e) => return Err(e.context("Reading from the mbox daemon")),
        };
        match reply {
            Some(Reply::Message { text }) if show => eprintln!("{text}"),
            Some(Reply::Message { .. } | Reply::Keepalive) => {}
            Some(Reply::Ok { value }) => {
                reader.get_ref().set_read_timeout(None)?;
                return Ok((value, reader));
            }
            Some(Reply::Error { message }) => return Err(anyhow!(message)),
            None => return Err(not_running()),
        }
    }
}

fn is_timeout(e: &anyhow::Error) -> bool {
    e.downcast_ref::<io::Error>().is_some_and(|e| {
        matches!(
            e.kind(),
            io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
        )
    })
}

fn request<T: DeserializeOwned>(request: Request) -> Result<T> {
    let (value, _) = exchange(request, true)?;
    Ok(serde_json::from_value(value)?)
}

/// The VM name from `<name>.mbox.test` or a bare `<name>`.
fn name_from_host(host: &str) -> String {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    match host.strip_suffix(DOMAIN).and_then(|h| h.strip_suffix('.')) {
        Some(name) => name.to_string(),
        None => host,
    }
}

/// Connect stdin/stdout to `port` on the VM, through its gvproxy here in
/// the sandbox, starting the VM first if needed.
fn ssh_proxy(host: &str, port: u16) -> Result<()> {
    let name = name_from_host(host);
    // Quietly: ssh shows the proxy's stderr.
    exchange(Request::Start { slug: name.clone() }, false)?;
    let (stream, first) = net::connect(&name, port)?;
    let mut to_vm = stream.try_clone()?;
    std::thread::spawn(move || {
        let _ = copy(&mut io::stdin().lock(), &mut to_vm);
        let _ = to_vm.shutdown(Shutdown::Write);
    });
    let mut stdout = io::stdout().lock();
    stdout.write_all(&first)?;
    stdout.flush()?;
    copy(&mut &stream, &mut stdout)?;
    Ok(())
}

/// Like io::copy, but flushes after every write (stdout is line-buffered).
fn copy(from: &mut impl Read, to: &mut impl Write) -> io::Result<()> {
    let mut buf = [0u8; 32 * 1024];
    loop {
        let n = match from.read(&mut buf) {
            Ok(0) => return Ok(()),
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        to.write_all(&buf[..n])?;
        to.flush()?;
    }
}

/// The sandbox's ssh public key, generating a key pair the first time.
fn ssh_public_key() -> Result<String> {
    let home = PathBuf::from(std::env::var_os("HOME").context("HOME is not set")?);
    let ssh = home.join(".ssh");
    for name in ["id_ed25519", "id_rsa"] {
        let public = ssh.join(format!("{name}.pub"));
        if public.exists() {
            return Ok(std::fs::read_to_string(&public)
                .with_context(|| format!("Can't read {}", public.display()))?
                .trim()
                .to_string());
        }
    }
    let key = ssh.join("id_ed25519");
    eprintln!("Generating an ssh key ({})", key.display());
    std::fs::create_dir_all(&ssh)?;
    let status = Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", "", "-f"])
        .arg(&key)
        .status()
        .context("Can't run ssh-keygen")?;
    if !status.success() {
        bail!("ssh-keygen failed");
    }
    Ok(std::fs::read_to_string(key.with_extension("pub"))?
        .trim()
        .to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn verify() {
        Cli::command().debug_assert();
    }

    #[test]
    fn hosts() {
        assert_eq!(name_from_host("fixture.mbox.test"), "fixture");
        assert_eq!(name_from_host("Fixture.MBOX.test."), "fixture");
        assert_eq!(name_from_host("fixture"), "fixture");
    }
}
