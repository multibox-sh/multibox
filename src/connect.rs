//! `mbox connect`: an interactive session in a sandbox or VM.

use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::argv;
use crate::exec::{Argv, command, find_exe, mbox_exe, quote};
use crate::openshell::{self, Sandbox, list_sandboxes};
use crate::paths::Dirs;
use crate::vm::{self, Owner};

/// What kind of box the name is, when given.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Sandbox,
    Vm,
}

/// What to connect to in the box.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Session {
    /// The sandbox's main process: its agent, or shell without one.
    Agent,
    /// A new shell (ssh, for a VM).
    Shell,
}

#[derive(Debug, PartialEq, Eq)]
enum Target {
    Sandbox(String),
    HostVm(String),
    /// A sandbox's VM, which the host has no network path to; `vm` is its
    /// name in the sandbox.
    SandboxVm {
        sandbox: String,
        vm: String,
    },
}

/// Connect to `name`; only returns on error.
pub fn connect(
    dirs: &Dirs,
    name: &str,
    kind: Option<Kind>,
    session: Option<Session>,
) -> Result<i32> {
    let vms: Vec<(String, Option<Owner>)> = if kind == Some(Kind::Sandbox) {
        vec![]
    } else {
        vm::records(dirs)?
            .into_iter()
            .map(|r| (r.slug, r.owner))
            .collect()
    };
    // Only sandboxes and their VMs need OpenShell: without it, a host VM
    // can't clash with a sandbox.
    let vm_owner = vms.iter().find(|(slug, _)| slug == name).map(|(_, o)| o);
    let sandboxes = match (kind, vm_owner, find_exe("openshell")) {
        (Some(Kind::Vm), None | Some(None), _) => vec![],
        (None, Some(None), Err(_)) => vec![],
        (_, _, openshell) => list_sandboxes(&openshell?)?,
    };
    let target = resolve(name, kind, &sandboxes, &vms)?;
    let find = |name: &str| match name {
        "mbox" => mbox_exe(),
        _ => find_exe(name),
    };
    let args = session_argv(&target, session, find)?;
    let err = command(&args).exec();
    Err(err).with_context(|| format!("Failed to run {}", args[0].to_string_lossy()))
}

/// `mbox connect --shell` for sandbox `name`, run with `mbox`, in a
/// window that closes when it exits.
pub fn sandbox_shell_argv(mbox: &Path, name: &str) -> Argv {
    argv![
        mbox,
        "connect",
        "--shell",
        "--sandbox",
        "--hold-on-error",
        "--",
        name
    ]
}

/// The box `name` refers to, given the sandboxes and the VMs' (slug, owner).
fn resolve(
    name: &str,
    kind: Option<Kind>,
    sandboxes: &[Sandbox],
    vms: &[(String, Option<Owner>)],
) -> Result<Target> {
    let sandbox = kind != Some(Kind::Vm) && sandboxes.iter().any(|s| s.name == name);
    let vm = match kind {
        Some(Kind::Sandbox) => None,
        _ => vms.iter().find(|(slug, _)| slug == name),
    };
    match (sandbox, vm) {
        (true, Some(_)) => {
            bail!("There's both a sandbox and a VM named '{name}'; give --sandbox or --vm")
        }
        (true, None) => Ok(Target::Sandbox(name.into())),
        (false, Some((slug, None))) => Ok(Target::HostVm(slug.clone())),
        (false, Some((slug, Some(owner)))) => {
            if !sandboxes.iter().any(|s| s.id == owner.sandbox_id) {
                bail!(
                    "VM '{slug}' belonged to sandbox '{}', which no longer exists",
                    owner.sandbox_name
                );
            }
            let vm = slug
                .strip_suffix(&format!(".{}", owner.sandbox_name))
                .with_context(|| format!("VM '{slug}' isn't named <vm>.<sandbox>"))?;
            Ok(Target::SandboxVm {
                sandbox: owner.sandbox_name.clone(),
                vm: vm.into(),
            })
        }
        (false, None) => bail!(match kind {
            Some(Kind::Sandbox) => format!("No sandbox named '{name}'"),
            Some(Kind::Vm) => format!("No VM named '{name}'"),
            None => format!("No sandbox or VM named '{name}' (see 'mbox list')"),
        }),
    }
}

/// The command that opens `session` in `target`; `find` finds programs.
fn session_argv(
    target: &Target,
    session: Option<Session>,
    find: impl Fn(&str) -> Result<PathBuf>,
) -> Result<Argv> {
    let openshell = || find("openshell");
    Ok(match (target, session) {
        (Target::Sandbox(name), None | Some(Session::Agent)) => {
            openshell::connect_argv(&openshell()?, name)
        }
        (Target::Sandbox(name), Some(Session::Shell)) => openshell::shell_argv(&openshell()?, name),
        (Target::HostVm(slug) | Target::SandboxVm { vm: slug, .. }, Some(Session::Agent)) => {
            bail!("'{slug}' is a VM, which has no agent")
        }
        (Target::HostVm(slug), _) => ssh_argv(&find("ssh")?, &find("mbox")?, slug)?,
        // The sandbox's image has the ssh configuration for its VMs.
        (Target::SandboxVm { sandbox, vm }, _) => {
            let mut args = argv![openshell()?, "sandbox", "exec", "-n", sandbox, "--"];
            args.extend(argv!["ssh", format!("{vm}.mbox.test")]);
            args
        }
    })
}

/// ssh to host VM `slug` through `mbox vm ssh-proxy`, with the settings
/// the documentation gives for `*.mbox.test`, so that they needn't be in
/// `~/.ssh/config`.
fn ssh_argv(ssh: &Path, mbox: &Path, slug: &str) -> Result<Argv> {
    let mbox = mbox
        .to_str()
        .with_context(|| format!("{} isn't UTF-8", mbox.display()))?;
    // ssh runs the ProxyCommand with the shell, after expanding % tokens.
    let proxy = format!("{} vm ssh-proxy %h %p", quote(mbox).replace('%', "%%"));
    let mut args = argv![ssh];
    for option in [
        format!("ProxyCommand={proxy}"),
        "User=mbox".into(),
        "StrictHostKeyChecking=no".into(),
        "UserKnownHostsFile=/dev/null".into(),
        "LogLevel=ERROR".into(),
    ] {
        args.extend(argv!["-o", option]);
    }
    args.push(format!("{slug}.mbox.test").into());
    Ok(args)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exec::display;

    fn sandbox(id: &str, name: &str) -> Sandbox {
        Sandbox {
            id: id.into(),
            name: name.into(),
            phase: "Ready".into(),
            ..Sandbox::default()
        }
    }

    fn owner(id: &str, name: &str) -> Option<Owner> {
        Some(Owner {
            sandbox_id: id.into(),
            sandbox_name: name.into(),
        })
    }

    #[test]
    fn resolving() {
        let sandboxes = [sandbox("u1", "sb"), sandbox("u2", "both")];
        let vms = [
            ("host".to_string(), None),
            ("both".to_string(), None),
            ("test1.sb".to_string(), owner("u1", "sb")),
            ("old.gone".to_string(), owner("u0", "gone")),
            ("reused.sb".to_string(), owner("u0", "sb")),
        ];
        let r = |name, kind| resolve(name, kind, &sandboxes, &vms);
        let err = |name, kind| r(name, kind).unwrap_err().to_string();

        assert_eq!(r("sb", None).unwrap(), Target::Sandbox("sb".into()));
        assert_eq!(r("host", None).unwrap(), Target::HostVm("host".into()));
        assert_eq!(
            r("test1.sb", None).unwrap(),
            Target::SandboxVm {
                sandbox: "sb".into(),
                vm: "test1".into()
            }
        );

        // A name that's both needs --sandbox or --vm.
        assert!(err("both", None).contains("give --sandbox or --vm"));
        let both = |kind| r("both", Some(kind)).unwrap();
        assert_eq!(both(Kind::Sandbox), Target::Sandbox("both".into()));
        assert_eq!(both(Kind::Vm), Target::HostVm("both".into()));

        assert_eq!(err("host", Some(Kind::Sandbox)), "No sandbox named 'host'");
        assert_eq!(err("sb", Some(Kind::Vm)), "No VM named 'sb'");
        assert_eq!(
            err("nope", None),
            "No sandbox or VM named 'nope' (see 'mbox list')"
        );

        // The VM's sandbox is gone, or its name was reused.
        assert!(err("old.gone", None).contains("no longer exists"));
        assert!(err("reused.sb", None).contains("no longer exists"));
    }

    #[test]
    fn sessions() {
        let find = |name: &str| Ok(PathBuf::from(name));
        let argv = |target, session| display(&session_argv(&target, session, find).unwrap());
        let sb = || Target::Sandbox("sb".into());
        assert_eq!(argv(sb(), None), "openshell sandbox connect sb");
        assert_eq!(
            argv(sb(), Some(Session::Agent)),
            "openshell sandbox connect sb"
        );
        assert_eq!(
            argv(sb(), Some(Session::Shell)),
            "openshell sandbox exec -n sb -- /bin/bash"
        );
        let sandbox_vm = || Target::SandboxVm {
            sandbox: "sb".into(),
            vm: "test1".into(),
        };
        assert_eq!(
            argv(sandbox_vm(), None),
            "openshell sandbox exec -n sb -- ssh test1.mbox.test"
        );
        assert_eq!(
            argv(Target::HostVm("host".into()), Some(Session::Shell)),
            display(&ssh_argv(Path::new("ssh"), Path::new("mbox"), "host").unwrap())
        );
        for vm in [Target::HostVm("host".into()), sandbox_vm()] {
            let err = session_argv(&vm, Some(Session::Agent), find).unwrap_err();
            assert!(err.to_string().contains("has no agent"), "{err}");
        }
    }

    #[test]
    fn shell_args() {
        assert_eq!(
            display(&sandbox_shell_argv(Path::new("mbox"), "-sb")),
            "mbox connect --shell --sandbox --hold-on-error -- -sb"
        );
    }

    #[test]
    fn ssh_args() {
        let args = ssh_argv(
            Path::new("ssh"),
            Path::new("/opt/my mbox/100%/mbox"),
            "host",
        );
        assert_eq!(
            display(&args.unwrap()),
            "ssh -o 'ProxyCommand='\"'\"'/opt/my mbox/100%%/mbox'\"'\"' vm ssh-proxy %h %p' \
             -o User=mbox -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null \
             -o LogLevel=ERROR host.mbox.test"
        );
    }
}
