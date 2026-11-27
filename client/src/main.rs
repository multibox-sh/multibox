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

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::path::PathBuf;
use std::process::Command;

use anyhow::{Context, Result, anyhow, bail};
use clap::{Parser, Subcommand};
use serde::de::DeserializeOwned;

use protocol::{
    Created, Envelope, PROTOCOL_VERSION, Reply, Request, VmInfo, build_id, read_line, write_line,
    write_token,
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
        /// Name of the VM (also its hostname)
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
}

fn main() {
    let cli = Cli::parse();
    let Top::Vm(cmd) = cli.command;
    if let Err(e) = run(cmd) {
        eprintln!("mbox: {e:#}");
        std::process::exit(1);
    }
}

fn run(cmd: VmCommand) -> Result<()> {
    match cmd {
        VmCommand::List => list(),
        VmCommand::Create { image, name } => {
            let ssh_key = ssh_public_key()?;
            let created: Created = request(Request::Create {
                image,
                slug: name,
                ssh_key,
            })?;
            println!("ssh {}", created.hostname);
            Ok(())
        }
        VmCommand::Start { name } => request(Request::Start { slug: name }),
        VmCommand::Stop { name } => request(Request::Stop { slug: name }),
        VmCommand::Restart { name } => request(Request::Restart { slug: name }),
        VmCommand::Delete { name } => request(Request::Delete { slug: name }),
        VmCommand::SshProxy { hostname, port } => ssh_proxy(&hostname, port),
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

/// Send `request` and read replies up to the final one, printing progress.
fn exchange(request: Request) -> Result<(serde_json::Value, BufReader<TcpStream>)> {
    let stream = connect()?;
    write_line(
        &mut stream.try_clone()?,
        &Envelope {
            protocol: PROTOCOL_VERSION,
            build: build_id(),
            request,
        },
    )?;
    let mut reader = BufReader::new(stream);
    loop {
        match read_line::<Reply>(&mut reader).context("Reading from the mbox daemon")? {
            Some(Reply::Message { text }) => eprintln!("{text}"),
            Some(Reply::Ok { value }) => return Ok((value, reader)),
            Some(Reply::Error { message }) => return Err(anyhow!(message)),
            None => bail!("The mbox daemon closed the connection"),
        }
    }
}

fn request<T: DeserializeOwned>(request: Request) -> Result<T> {
    let (value, _) = exchange(request)?;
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

fn ssh_proxy(host: &str, port: u16) -> Result<()> {
    let (_, mut reader) = exchange(Request::Connect {
        slug: name_from_host(host),
        port,
    })?;
    let mut to_vm = reader.get_ref().try_clone()?;
    std::thread::spawn(move || {
        let _ = copy(&mut io::stdin().lock(), &mut to_vm);
        let _ = to_vm.shutdown(Shutdown::Write);
    });
    let mut stdout = io::stdout().lock();
    // What the reader already has buffered comes first.
    let buffered = reader.buffer().to_vec();
    reader.consume(buffered.len());
    stdout.write_all(&buffered)?;
    stdout.flush()?;
    copy(reader.get_mut(), &mut stdout)?;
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
