//! Features: what goes into a sandbox's image and network policy.
//!
//! A sandbox's features come from its repository's configuration, the
//! defaults (unless `--no-default-features`), its agent (`agent:claude-code`,
//! `agent:codex`), and `--feature` options. Each feature can add packages
//! to the image's one `dnf install`, Containerfile snippets (run as root,
//! or as the sandbox user), and network policy entries, including VM
//! egress: what the sandbox's VMs may reach, through gvproxy. The catalog
//! is fixed, in [`FEATURES`].
//!
//! What every sandbox needs isn't a feature: the in-sandbox mbox client
//! and its policy, git and GitHub access, ssh for VMs, and gvproxy. When
//! `fedora.mirror` is set, image builds use the mirror, and VMs may reach
//! it.
//!
//! The Containerfile and the policy are generated with the features in
//! catalog order, so they don't depend on the order features are listed
//! in.

use std::collections::BTreeSet;

use anyhow::{Result, bail};

use crate::vm::cloudinit::DISABLE_OPENH264;

pub struct Feature {
    pub name: &'static str,
    pub description: &'static str,
    /// Fedora packages to install.
    pub packages: &'static [&'static str],
    /// Containerfile lines run as root, after the packages are installed.
    pub root: &'static str,
    /// Containerfile lines run as the sandbox user.
    pub user: &'static str,
    /// Entries for the policy's `network_policies`, indented by two spaces.
    pub policy: &'static str,
    /// Hosts the sandbox's VMs may reach on port 443.
    pub vm_egress: &'static [&'static str],
}

const NONE: Feature = Feature {
    name: "",
    description: "",
    packages: &[],
    root: "",
    user: "",
    policy: "",
    vm_egress: &[],
};

/// All features, in the order they're applied.
pub const FEATURES: &[Feature] = &[
    Feature {
        name: "tool:baseutils",
        description: "jq, Python 3, diffutils, and less",
        packages: &["jq", "python3", "diffutils", "less"],
        ..NONE
    },
    Feature {
        name: "tool:make",
        description: "make",
        packages: &["make"],
        ..NONE
    },
    Feature {
        name: "tool:rsync",
        description: "rsync",
        packages: &["rsync"],
        ..NONE
    },
    Feature {
        name: "tool:shellcheck",
        description: "ShellCheck",
        packages: &["ShellCheck"],
        ..NONE
    },
    Feature {
        name: "tool:node",
        description: "Node.js 24, with access to the npm registry",
        packages: &["nodejs24"],
        policy: r#"  npm:
    name: npm
    endpoints:
      - { host: registry.npmjs.org, port: 443 }
    binaries:
      - { path: /usr/bin/node }
"#,
        ..NONE
    },
    Feature {
        name: "tool:uv",
        description: "Python and uv, with access to PyPI and Python downloads",
        packages: &["python3", "uv"],
        policy: r#"  pypi:
    name: pypi
    endpoints:
      - { host: pypi.org, port: 443 }
      - { host: files.pythonhosted.org, port: 443 }
      # uv python install downloads from python-build-standalone on GitHub
      - host: github.com
        port: 443
        protocol: rest
        access: read-only
        enforcement: enforce
      - { host: objects.githubusercontent.com, port: 443 }
      - { host: release-assets.githubusercontent.com, port: 443 }
      # uv resolves python-build-standalone release metadata via the GitHub API
      - host: api.github.com
        port: 443
        protocol: rest
        access: read-only
        enforcement: enforce
      - { host: downloads.python.org, port: 443 }
    binaries:
      - { path: /sandbox/.venv/bin/python }
      - { path: /sandbox/.venv/bin/python3 }
      - { path: /sandbox/.venv/bin/pip }
      - { path: /app/.venv/bin/python }
      - { path: /app/.venv/bin/python3 }
      - { path: /app/.venv/bin/pip }
      - { path: /usr/bin/uv }
      # Managed Python installations from uv python install
      - { path: "/sandbox/.uv/python/**" }
"#,
        ..NONE
    },
    Feature {
        name: "tool:rust",
        description: "Rust (Fedora's cargo, rustc, clippy, rustfmt), with access to crates.io",
        packages: &["cargo", "rustc", "clippy", "rustfmt", "gcc"],
        // tls: skip, like VM egress to the same hosts (vm-egress:crates.io):
        // OpenShell refuses a host:port with different TLS handling in two
        // rules.
        policy: r#"  crates_io:
    name: crates-io
    endpoints:
      - { host: index.crates.io, port: 443, tls: skip }
      - { host: static.crates.io, port: 443, tls: skip }
    binaries:
      - { path: /usr/bin/cargo }
"#,
        ..NONE
    },
    Feature {
        name: "tool:tuicr",
        description: "tuicr, for reviewing the agent's changes",
        root: "RUN curl -fsSL https://tuicr.dev/install.sh | \
               TUICR_INSTALL_YES=1 TUICR_INSTALL_DIR=/usr/local/bin sh\n",
        ..NONE
    },
    Feature {
        name: "agent:codex",
        description: "Codex",
        root: "RUN curl -fsSL https://chatgpt.com/codex/install.sh | \
               CODEX_HOME=/usr/local/lib/codex CODEX_INSTALL_DIR=/usr/local/bin sh\n",
        ..NONE
    },
    Feature {
        name: "agent:claude-code",
        description: "Claude Code",
        // Claude Code explicitly doesn't support root installs.
        user: "RUN . /sandbox/.bashrc && curl -fsSL https://claude.ai/install.sh | bash\n",
        policy: r#"  claude_code:
    name: claude-code
    endpoints:
      - {
          host: api.anthropic.com,
          port: 443,
          protocol: rest,
          enforcement: enforce,
          access: full,
        }
      - { host: statsig.anthropic.com, port: 443 }
      - { host: sentry.io, port: 443 }
      - { host: raw.githubusercontent.com, port: 443 }
      - { host: platform.claude.com, port: 443 }
    binaries:
      - { path: /sandbox/.local/bin/claude }
      - { path: /sandbox/.local/share/claude/versions/* }
"#,
        ..NONE
    },
    Feature {
        name: "docs:agents",
        description: "Read Codex and Claude Code documentation",
        policy: r#"  agent_docs:
    name: agent-docs
    endpoints:
      - host: code.claude.com
        port: 443
        protocol: rest
        enforcement: enforce
        rules:
          - allow: { method: GET, path: "/docs/**" }
          - allow: { method: HEAD, path: "/docs/**" }
      - host: learn.chatgpt.com
        port: 443
        protocol: rest
        enforcement: enforce
        rules:
          - allow: { method: GET, path: "/docs/**" }
          - allow: { method: HEAD, path: "/docs/**" }
    binaries:
      # Any fetch client can read the docs. The endpoints enforce GET and
      # HEAD under /docs/ on the two vendors' documentation hosts.
      - { path: "/**" }
"#,
        ..NONE
    },
    Feature {
        name: "vm-egress:rhel",
        description: "VMs: Red Hat registration and the RHEL CDN",
        vm_egress: &["subscription.rhsm.redhat.com", "cdn.redhat.com"],
        ..NONE
    },
    Feature {
        name: "vm-egress:crates.io",
        description: "VMs: crates.io",
        vm_egress: &["index.crates.io", "static.crates.io"],
        ..NONE
    },
    Feature {
        name: "vm-egress:fedora-registry",
        description: "VMs: Fedora container images",
        // The registry redirects blob downloads to its CDN host.
        vm_egress: &[
            "registry.fedoraproject.org",
            "cdn.registry.fedoraproject.org",
        ],
        ..NONE
    },
    // Not github.com, for OpenShell's release RPMs: the sandbox's own rules
    // for github.com are L7, and OpenShell refuses a host:port with
    // different TLS handling in two rules. Download them in the sandbox
    // instead (see dev/vm-setup.sh).
    Feature {
        name: "vm-egress:openshell",
        description: "VMs: OpenShell's container images",
        // OpenShell's images are on quay.io (since 0.1.10), whose layers
        // come from its CDN hosts.
        vm_egress: &["quay.io", "cdn01.quay.io", "cdn02.quay.io", "cdn03.quay.io"],
        ..NONE
    },
];

/// Features every sandbox gets unless created with `--no-default-features`.
pub const DEFAULT_FEATURES: &[&str] = &["tool:baseutils", "tool:tuicr", "vm-egress:rhel"];

pub fn find(name: &str) -> Option<&'static Feature> {
    FEATURES.iter().find(|f| f.name == name)
}

/// Check feature names.
pub fn validate<S: AsRef<str>>(names: &[S]) -> Result<()> {
    for name in names {
        let name = name.as_ref();
        if find(name).is_none() {
            bail!("Unknown feature '{name}' (see 'mbox feature list')");
        }
    }
    Ok(())
}

/// The features named, in catalog order, without duplicates.
pub fn resolve<S: AsRef<str>>(names: &[S]) -> Result<Vec<&'static Feature>> {
    validate(names)?;
    let names: BTreeSet<&str> = names.iter().map(|n| n.as_ref()).collect();
    Ok(FEATURES.iter().filter(|f| names.contains(f.name)).collect())
}

/// Packages every image gets.
const CORE_PACKAGES: &[&str] = &[
    "ca-certificates",
    "curl",
    "gh",
    "git",
    "gvisor-tap-vsock",
    "gzip",
    "openssh-clients",
    "tar",
    "tzdata",
];

const DNF_INSTALL: &str = "dnf install -y --setopt=install_weak_deps=False";

/// Lines that point dnf at the mirror (with the repo files from
/// [`crate::vm::cloudinit::fedora_repo_files`] in `repos/` in the context).
fn mirror_lines(mirror: bool) -> String {
    if mirror {
        format!("COPY repos/ /etc/yum.repos.d/\nRUN {DISABLE_OPENH264}\n")
    } else {
        String::new()
    }
}

/// The image's Containerfile.
pub fn containerfile(features: &[&Feature], mirror: bool) -> String {
    let packages: BTreeSet<&str> = CORE_PACKAGES
        .iter()
        .chain(features.iter().flat_map(|f| f.packages))
        .copied()
        .collect();
    let packages: Vec<&str> = packages.into_iter().collect();
    let names: Vec<&str> = features.iter().map(|f| f.name).collect();
    let mut out = String::new();
    out.push_str(&format!(
        "# Generated by mbox. Features: {}\n\n",
        if names.is_empty() {
            "(none)".into()
        } else {
            names.join(" ")
        }
    ));
    out.push_str("ARG BASE_IMAGE=registry.fedoraproject.org/fedora:latest\n\n");
    out.push_str("# The in-sandbox mbox client (client/ in the mbox sources)\n");
    out.push_str("FROM ${BASE_IMAGE} AS client\n");
    out.push_str(&mirror_lines(mirror));
    out.push_str(&format!("RUN {DNF_INSTALL} cargo && dnf clean all\n"));
    out.push_str(
        "WORKDIR /build\n\
         COPY client/Cargo.toml client/Cargo.lock client/\n\
         COPY client/src client/src\n\
         COPY src/daemon/protocol.rs src/daemon/\n\
         RUN cargo build --release --locked --manifest-path client/Cargo.toml\n\n",
    );
    out.push_str("FROM ${BASE_IMAGE}\n\nUSER root\n");
    out.push_str(&mirror_lines(mirror));
    out.push_str(&format!(
        "RUN {DNF_INSTALL} \\\n        {} && \\\n    dnf clean all\n\n",
        packages.join(" ")
    ));
    for f in features.iter().filter(|f| !f.root.is_empty()) {
        out.push_str(&format!("# {}\n{}\n", f.name, f.root));
    }
    out.push_str(
        "ADD entrypoint.sh /usr/local/bin/\n\
         RUN useradd -d /sandbox -m sandbox\n\n\
         USER sandbox\n\
         WORKDIR /sandbox\n\
         ADD bashrc /sandbox/.bashrc\n\n",
    );
    for f in features.iter().filter(|f| !f.user.is_empty()) {
        out.push_str(&format!("# {}\n{}\n", f.name, f.user));
    }
    out.push_str(
        "# Last, so that changing them doesn't redo the installs above.\n\
         COPY --from=client /build/client/target/release/mbox /usr/local/bin/mbox\n\
         COPY ssh_config /etc/ssh/ssh_config.d/50-mbox.conf\n",
    );
    if features.iter().any(|f| f.name.starts_with("agent:")) {
        out.push_str(
            "# The agents' instructions\n\
             COPY --chown=sandbox:sandbox instructions.md /sandbox/.claude/CLAUDE.md\n\
             COPY --chown=sandbox:sandbox instructions.md /sandbox/.codex/AGENTS.md\n",
        );
    }
    out
}

const INSTRUCTIONS: &str = include_str!("../containers/sandbox/instructions.md");

/// The agents' instructions, with the sandbox's documentation access and VM egress.
pub fn instructions(features: &[&Feature], mirror_host: Option<&str>) -> String {
    let mut egress: Vec<String> = features
        .iter()
        .filter(|f| !f.vm_egress.is_empty())
        .map(|f| {
            let what = f.description.strip_prefix("VMs: ").unwrap_or(f.description);
            format!("  - {what} ({})", f.vm_egress.join(", "))
        })
        .collect();
    if let Some(host) = mirror_host {
        egress.push(format!(
            "  - the Fedora mirror ({host}), so `dnf install` works in Fedora VMs"
        ));
    }
    if egress.is_empty() {
        egress.push("  - nothing: this sandbox's VMs have no network access".into());
    }
    let fedora = if mirror_host.is_some() {
        " (Fedora VMs use the Fedora mirror for packages)"
    } else {
        ""
    };
    let mut text = INSTRUCTIONS
        .replace("{{VM_EGRESS}}", &egress.join("\n"))
        .replace("{{FEDORA_IMAGES}}", fedora);
    if features.iter().any(|f| f.name == "docs:agents") {
        text.push_str(
            "\n# Coding agent documentation\n\n\
             Use `curl -fsS` to fetch the Markdown indexes for Codex and Claude Code.\n\
             They link to the CLI, authentication, and configuration guides.\n\n\
             - Codex: https://learn.chatgpt.com/docs/llms.txt\n\
             - Claude Code: https://code.claude.com/docs/llms.txt\n",
        );
    }
    text
}

/// The policy's fixed part: filesystem and process settings, and the
/// network access every sandbox has.
const POLICY_HEAD: &str = r#"version: 1

# --- Sandbox setup configuration (queried once at startup) ---

filesystem_policy:
  include_workdir: true
  read_only:
    - /usr
    - /bin
    - /lib
    - /proc
    - /dev/urandom
    - /etc
    - /var/log
  read_write:
    - /tmp
    # SQLite puts its temporary files here (Codex's state database needs
    # them), and other programs expect it to be writable like /tmp.
    - /var/tmp
    - /dev/null

landlock:
  compatibility: best_effort

# --- Network policies (queried per-CONNECT request) ---
#
# Each named policy maps a set of allowed (binary, endpoint) pairs.
# Binary identity is resolved via /proc/net/tcp inode lookup + /proc/{pid}/exe.
# Ancestors (/proc/{pid}/status PPid walk) and cmdline paths are also matched.
# SHA256 integrity is enforced in Rust via trust-on-first-use, not here.

network_policies:
  mbox_daemon:
    # The mbox daemon on the host, for managing this sandbox's VMs. The
    # stream to a VM can be quiet until the VM speaks, so no TLS handling.
    name: mbox-daemon
    endpoints:
      - { host: host.openshell.internal, port: 29348, protocol: tcp, tls: skip }
    binaries:
      - { path: /usr/local/bin/mbox }

  github_ssh_over_https:
    name: github-ssh-over-https
    endpoints:
      - host: github.com
        port: 443
        protocol: rest
        enforcement: enforce
        rules:
          # Git Smart HTTP read-only: allow clone, fetch, pull
          # Discovery (query string is included in path matching)
          - allow:
              method: GET
              path: "/**/info/refs*"
          # Data transfer for reads (all repos)
          - allow:
              method: POST
              path: "/**/git-upload-pack"
          # Data transfer for writes
          - allow:
              method: POST
              path: "/**/git-receive-pack"
    binaries:
      - { path: /usr/bin/git }

  github_downloads:
    # Release assets etc., for gh (e.g. gh release download), which only
    # gets github.com and api.github.com from the repository's provider.
    name: github-downloads
    endpoints:
      - { host: objects.githubusercontent.com, port: 443 }
      - { host: release-assets.githubusercontent.com, port: 443 }
    binaries:
      - { path: /usr/bin/gh }
"#;

/// The sandbox's policy, with `extra` entries for `network_policies` (like
/// [`Feature::policy`]) after the features': the agent's login, if any.
/// `mirror_host` is the Fedora mirror's host, which VMs may reach.
pub fn policy(features: &[&Feature], extra: &str, mirror_host: Option<&str>) -> String {
    let mut out = String::from("# Generated by mbox.\n\n");
    out.push_str(POLICY_HEAD);
    for f in features.iter().filter(|f| !f.policy.is_empty()) {
        out.push_str(&format!("\n  # {}\n{}", f.name, f.policy));
    }
    if !extra.is_empty() {
        out.push('\n');
        out.push_str(extra);
    }
    // VM traffic leaves through gvproxy. tls: skip passes the guest's TLS
    // through untouched, so the guest needs no CA (and RHEL's entitlement
    // certificates work).
    let mut vm_hosts: Vec<(&str, &str)> = features
        .iter()
        .flat_map(|f| f.vm_egress.iter().map(move |h| (f.name, *h)))
        .collect();
    if let Some(host) = mirror_host {
        vm_hosts.push(("fedora.mirror", host));
    }
    let mut seen = BTreeSet::new();
    vm_hosts.retain(|(_, h)| seen.insert(*h));
    if !vm_hosts.is_empty() {
        out.push_str(
            "\n  vm_egress:\n    # What this sandbox's VMs may reach, through gvproxy.\n    \
             name: vm-egress\n    endpoints:\n",
        );
        for (from, host) in vm_hosts {
            out.push_str(&format!(
                "      - {{ host: {host}, port: 443, tls: skip }} # {from}\n"
            ));
        }
        out.push_str("    binaries:\n      - { path: /usr/libexec/podman/gvproxy }\n");
    }
    out
}

/// The host of a mirror URL, e.g. `dl.fedoraproject.org`.
pub fn url_host(url: &str) -> Option<&str> {
    let rest = url.split_once("://")?.1;
    let host = rest.split(['/', ':']).next()?;
    (!host.is_empty()).then_some(host)
}

/// `mbox feature list`
pub fn list() {
    let rows: Vec<[String; 3]> =
        std::iter::once(["NAME".into(), "DEFAULT".into(), "DESCRIPTION".into()])
            .chain(FEATURES.iter().map(|f| {
                [
                    f.name.to_string(),
                    if DEFAULT_FEATURES.contains(&f.name) {
                        "yes"
                    } else {
                        ""
                    }
                    .to_string(),
                    f.description.to_string(),
                ]
            }))
            .collect();
    crate::list::print_table(&rows);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog() {
        let mut names = BTreeSet::new();
        for f in FEATURES {
            assert!(names.insert(f.name), "{} is listed twice", f.name);
            assert!(f.root.is_empty() || f.root.ends_with('\n'), "{}", f.name);
            assert!(f.user.is_empty() || f.user.ends_with('\n'), "{}", f.name);
            assert!(
                f.policy.is_empty() || f.policy.starts_with("  "),
                "{}",
                f.name
            );
        }
        validate(DEFAULT_FEATURES).unwrap();
        assert!(validate(&["tool:nope"]).is_err());
    }

    /// The endpoint lines for `host` in a policy snippet.
    fn endpoint_lines<'a>(policy: &'a str, host: &str) -> Vec<&'a str> {
        let mut lines: Vec<&str> = policy.lines().collect();
        // Multi-line endpoints: just check that their host isn't there.
        lines.retain(|l| {
            l.contains(&format!("host: {host},"))
                || l.trim_end().ends_with(&format!("host: {host}"))
        });
        lines
    }

    #[test]
    fn vm_egress_doesnt_conflict() {
        // OpenShell refuses a host:port with different TLS handling in two
        // rules, and VM egress is tls: skip.
        for vm in FEATURES {
            for host in vm.vm_egress {
                assert!(
                    endpoint_lines(POLICY_HEAD, host).is_empty(),
                    "{host} ({}) is in the fixed policy",
                    vm.name
                );
                for f in FEATURES {
                    for line in endpoint_lines(f.policy, host) {
                        assert!(
                            line.contains("tls: skip"),
                            "{host} ({}) is in {}'s policy without tls: skip",
                            vm.name,
                            f.name
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn resolves_in_catalog_order() {
        let fs = resolve(&[
            "agent:claude-code",
            "tool:make",
            "tool:make",
            "tool:baseutils",
        ])
        .unwrap();
        let names: Vec<&str> = fs.iter().map(|f| f.name).collect();
        assert_eq!(names, ["tool:baseutils", "tool:make", "agent:claude-code"]);
    }

    #[test]
    fn baseutils_packages() {
        let baseutils = containerfile(&resolve(&["tool:baseutils"]).unwrap(), false);
        let minimal = containerfile(&[], false);
        for package in ["diffutils", "jq", "less", "python3"] {
            assert!(baseutils.split_whitespace().any(|word| word == package));
            assert!(!minimal.split_whitespace().any(|word| word == package));
        }
        let with_uv = containerfile(&resolve(&["tool:baseutils", "tool:uv"]).unwrap(), false);
        assert_eq!(
            with_uv
                .split_whitespace()
                .filter(|word| *word == "python3")
                .count(),
            1
        );
    }

    #[test]
    fn containerfile_contents() {
        let fs = resolve(&["tool:uv", "agent:claude-code", "agent:codex", "tool:tuicr"]).unwrap();
        let text = containerfile(&fs, false);
        assert!(text.contains(" python3 "), "{text}");
        assert!(text.contains("gvisor-tap-vsock"));
        assert!(text.contains("codex/install.sh"));
        assert!(text.contains("claude.ai/install.sh"));
        assert!(!text.contains("yum.repos.d"));
        // Root installs come before the user is switched to.
        assert!(text.find("tuicr.dev").unwrap() < text.find("USER sandbox").unwrap());
        assert!(text.find("claude.ai").unwrap() > text.find("USER sandbox").unwrap());
        // One dnf install in the final stage.
        assert_eq!(text.matches("dnf install").count(), 2);

        let mirrored = containerfile(&[], true);
        assert_eq!(mirrored.matches("COPY repos/ /etc/yum.repos.d/").count(), 2);
        assert!(mirrored.contains("openh264.enabled=0"));
        assert!(mirrored.contains("Features: (none)"));
    }

    #[test]
    fn instructions_contents() {
        let fs = resolve(&["vm-egress:rhel", "agent:claude-code"]).unwrap();
        let text = instructions(&fs, Some("mirror.example"));
        assert!(!text.contains("{{"), "{text}");
        assert!(text.contains(
            "  - Red Hat registration and the RHEL CDN (subscription.rhsm.redhat.com, cdn.redhat.com)"
        ));
        assert!(text.contains("the Fedora mirror (mirror.example)"));
        assert!(text.contains("use the Fedora mirror"));
        let none = instructions(&[], None);
        assert!(none.contains("have no network access"));
        assert!(!none.contains("{{"));
        assert!(!none.contains("/docs/llms.txt"));
        let docs = instructions(&resolve(&["docs:agents"]).unwrap(), None);
        assert!(docs.contains("https://learn.chatgpt.com/docs/llms.txt"));
        assert!(docs.contains("https://code.claude.com/docs/llms.txt"));
        assert!(containerfile(&fs, false).contains("/sandbox/.claude/CLAUDE.md"));
        assert!(!containerfile(&[], false).contains("instructions.md"));
    }

    #[test]
    fn policy_contents() {
        let fs = resolve(&["agent:claude-code", "vm-egress:rhel", "vm-egress:openshell"]).unwrap();
        let text = policy(&fs, "", Some("mirror.example"));
        assert!(text.contains("  claude_code:\n"));
        assert!(text.contains("host: cdn.redhat.com, port: 443, tls: skip"));
        assert!(text.contains("host: mirror.example, port: 443, tls: skip } # fedora.mirror"));
        assert!(text.contains("/usr/libexec/podman/gvproxy"));
        assert_eq!(text.matches("  vm_egress:").count(), 1);
        assert!(!policy(&[], "", None).contains("vm_egress"));

        // Extra entries (the agent's login) come after the features'.
        assert!(!text.contains("chatgpt.com"), "{text}");
        let login = crate::agent::AgentType::Codex.login_policy();
        let text = policy(&fs, login, None);
        assert!(text.contains("host: chatgpt.com"), "{text}");
        assert!(text.find("codex_login:").unwrap() > text.find("claude_code:").unwrap());
    }

    #[test]
    fn agent_docs_are_opt_in() {
        let defaults = resolve(DEFAULT_FEATURES).unwrap();
        assert!(!policy(&defaults, "", None).contains("  agent_docs:\n"));

        let fs = resolve(&["docs:agents"]).unwrap();
        assert!(policy(&fs, "", None).contains("  agent_docs:\n"));
    }

    #[test]
    fn hosts() {
        assert_eq!(
            url_host("https://dl.fedoraproject.org/pub/fedora/linux"),
            Some("dl.fedoraproject.org")
        );
        assert_eq!(url_host("http://m.example:8080/x"), Some("m.example"));
        assert_eq!(url_host("nope"), None);
    }
}
