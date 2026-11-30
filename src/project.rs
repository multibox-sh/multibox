//! Agent clients, and the specification of a sandbox to create.

use std::collections::HashSet;
use std::fmt;

pub use crate::config::Repo;
use crate::feature;

/// https://github.com/ai-openshell/openshell/issues/4631
pub const MAX_NAME_LEN: usize = 19;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Client {
    Claude,
    Codex,
    Bare,
}

impl Client {
    pub const ALL: [Client; 3] = [Client::Claude, Client::Codex, Client::Bare];

    pub fn as_str(self) -> &'static str {
        match self {
            Client::Claude => "claude",
            Client::Codex => "codex",
            Client::Bare => "bare",
        }
    }

    fn index(self) -> usize {
        Self::ALL.iter().position(|&c| c == self).unwrap()
    }

    /// The client `step` positions away, wrapping around.
    pub fn cycle(self, step: isize) -> Client {
        let n = Self::ALL.len() as isize;
        Self::ALL[(self.index() as isize + step).rem_euclid(n) as usize]
    }
}

impl fmt::Display for Client {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// True if `slug` is usable as a task name / git branch / sandbox suffix.
pub fn is_valid_slug(slug: &str) -> bool {
    !slug.is_empty()
        && slug
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !slug.starts_with('-')
        && !slug.ends_with('-')
}

/// What to create: repository, task slug and client.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Spec {
    /// The repository's name, as given.
    pub project: String,
    /// The repository's configuration, once found (see [`Spec::resolve`]).
    pub repo: Option<Repo>,
    /// A sandbox without a repository (`--no-repo`), named just `slug`.
    pub no_repo: bool,
    pub slug: String,
    pub client: Option<Client>,
    /// Features beyond the project's, the defaults and the agent's.
    pub features: Vec<String>,
    /// Leave out [`feature::DEFAULT_FEATURES`].
    pub no_default_features: bool,
}

impl Spec {
    /// Look up [`Spec::project`] among `repos`.
    pub fn resolve(&mut self, repos: &[Repo]) {
        self.repo = repos.iter().find(|r| r.name == self.project).cloned();
    }

    pub fn prefix(&self) -> &str {
        self.repo.as_ref().map_or("", |r| r.prefix.as_str())
    }

    pub fn name(&self) -> String {
        if self.no_repo {
            self.slug.clone()
        } else {
            format!("{}-{}", self.prefix(), self.slug)
        }
    }

    pub fn max_slug(&self) -> usize {
        if self.no_repo {
            MAX_NAME_LEN
        } else {
            MAX_NAME_LEN.saturating_sub(self.prefix().len() + 1)
        }
    }

    /// Description of what's wrong with the spec, or None if it is valid.
    pub fn problem(&self, existing: &HashSet<String>) -> Option<String> {
        if !self.no_repo && self.repo.is_none() {
            return Some(if self.project.is_empty() {
                "Choose a repository (see 'mbox repo list'), or --no-repo".into()
            } else {
                format!(
                    "Unknown repository '{}' (see 'mbox repo list')",
                    self.project
                )
            });
        }
        if self.slug.is_empty() {
            return Some("A task name is required".into());
        }
        if !is_valid_slug(&self.slug) {
            return Some(
                "Task names may only contain a-z, 0-9 and '-', and can't start or end with '-'"
                    .into(),
            );
        }
        let name = self.name();
        if name.len() > MAX_NAME_LEN {
            return Some(format!(
                "Sandbox name '{name}' is too long ({} > {MAX_NAME_LEN} characters)",
                name.len()
            ));
        }
        if self.client.is_none() {
            let all: Vec<_> = Client::ALL.iter().map(|c| c.as_str()).collect();
            return Some(format!("Choose a client: {}", all.join(", ")));
        }
        if existing.contains(&name) {
            return Some(format!("Sandbox '{name}' already exists"));
        }
        if let Err(e) = feature::validate(&self.features) {
            return Some(e.to_string());
        }
        None
    }

    /// The names of the sandbox's features: the project's, the defaults
    /// (unless left out), the agent's, and any others asked for.
    pub fn feature_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.repo.as_ref().map_or(vec![], |r| r.features.clone());
        if !self.no_default_features {
            names.extend(feature::DEFAULT_FEATURES.iter().map(|f| f.to_string()));
        }
        match self.client {
            Some(Client::Claude) => names.push("agent:claude".into()),
            Some(Client::Codex) => names.push("agent:codex".into()),
            Some(Client::Bare) | None => {}
        }
        names.extend(self.features.iter().cloned());
        names
    }

    /// The sandbox's features, in the order they're applied.
    pub fn features(&self) -> anyhow::Result<Vec<&'static feature::Feature>> {
        feature::resolve(&self.feature_names())
    }

    /// The name of the sandbox's image: `mbox-<repo>-<client>`, or
    /// `mbox-none-<client>` without a repository.
    pub fn image_name(&self) -> String {
        let client = self.client.map_or("bare", Client::as_str);
        let repo = if self.no_repo { "none" } else { &self.project };
        format!("mbox-{repo}-{client}")
    }

    /// `<repo>/<task>` (or just `<name>` without a repository), as
    /// accepted on the command line.
    pub fn target(&self) -> String {
        if self.no_repo {
            self.slug.clone()
        } else {
            format!("{}/{}", self.project, self.slug)
        }
    }
}

/// Parse `<repo>/<task>`.
pub fn parse_target(target: &str) -> anyhow::Result<(String, String)> {
    match target.split_once('/') {
        Some((project, slug)) => Ok((project.to_string(), slug.to_string())),
        None => anyhow::bail!("Expected <repo>/<task>, got '{target}'"),
    }
}

/// linux-mcp-server's configuration, for tests.
#[cfg(test)]
pub fn test_repo() -> Repo {
    Repo {
        name: "linux-mcp-server".into(),
        url: "https://github.com/rhel-lightspeed/linux-mcp-server.git".into(),
        prefix: "mcp".into(),
        features: vec!["tool:make".into(), "tool:node".into(), "tool:uv".into()],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(slug: &str) -> Spec {
        Spec {
            project: "linux-mcp-server".into(),
            repo: Some(test_repo()),
            slug: slug.into(),
            client: Some(Client::Claude),
            ..Spec::default()
        }
    }

    #[test]
    fn slugs() {
        assert!(is_valid_slug("a"));
        assert!(is_valid_slug("fix-bug-2"));
        assert!(!is_valid_slug(""));
        assert!(!is_valid_slug("-a"));
        assert!(!is_valid_slug("a-"));
        assert!(!is_valid_slug("Fix"));
        assert!(!is_valid_slug("a_b"));
    }

    #[test]
    fn name_and_limits() {
        let s = spec("task");
        assert_eq!(s.name(), "mcp-task");
        assert_eq!(s.max_slug(), 15);
        assert_eq!(s.problem(&HashSet::new()), None);
    }

    #[test]
    fn problems() {
        let none = HashSet::new();
        assert!(spec("").problem(&none).unwrap().contains("required"));
        assert!(spec("a_b").problem(&none).unwrap().contains("may only"));
        assert!(
            spec("0123456789abcdef")
                .problem(&none)
                .unwrap()
                .contains("too long")
        );
        let mut s = spec("x");
        s.client = None;
        assert!(s.problem(&none).unwrap().starts_with("Choose a client"));
        s.project = "nope".into();
        s.resolve(&[test_repo()]);
        assert!(s.problem(&none).unwrap().starts_with("Unknown repository"));
        s.project = "linux-mcp-server".into();
        s.resolve(&[test_repo()]);
        assert_eq!(s.repo, Some(test_repo()));

        let existing: HashSet<String> = ["mcp-x".to_string()].into();
        assert!(spec("x").problem(&existing).unwrap().contains("exists"));
    }

    #[test]
    fn features() {
        let mut s = spec("x");
        let names =
            |s: &Spec| -> Vec<&str> { s.features().unwrap().iter().map(|f| f.name).collect() };
        assert_eq!(
            names(&s),
            [
                "tool:less",
                "tool:make",
                "tool:node",
                "tool:uv",
                "tool:tuicr",
                "agent:claude",
                "vm-egress:rhel"
            ]
        );
        assert_eq!(s.image_name(), "mbox-linux-mcp-server-claude");
        s.client = Some(Client::Bare);
        s.no_default_features = true;
        s.features = vec!["tool:rust".into()];
        assert_eq!(
            names(&s),
            ["tool:make", "tool:node", "tool:uv", "tool:rust"]
        );
        assert_eq!(s.image_name(), "mbox-linux-mcp-server-bare");
        s.features = vec!["tool:nope".into()];
        assert!(
            s.problem(&HashSet::new())
                .unwrap()
                .contains("Unknown feature")
        );
    }

    #[test]
    fn no_repo() {
        let s = Spec {
            no_repo: true,
            slug: "inner-test".into(),
            client: Some(Client::Bare),
            no_default_features: true,
            ..Spec::default()
        };
        assert_eq!(s.problem(&HashSet::new()), None);
        assert_eq!(s.name(), "inner-test");
        assert_eq!(s.target(), "inner-test");
        assert_eq!(s.image_name(), "mbox-none-bare");
        assert_eq!(s.max_slug(), MAX_NAME_LEN);
        assert!(s.features().unwrap().is_empty());
        let without = Spec {
            no_repo: false,
            ..s
        };
        assert!(
            without
                .problem(&HashSet::new())
                .unwrap()
                .contains("--no-repo")
        );
    }

    #[test]
    fn targets() {
        assert_eq!(
            parse_target("p/t").unwrap(),
            ("p".to_string(), "t".to_string())
        );
        assert!(parse_target("pt").is_err());
    }

    #[test]
    fn client_cycle() {
        assert_eq!(Client::Claude.cycle(1), Client::Codex);
        assert_eq!(Client::Claude.cycle(-1), Client::Bare);
        assert_eq!(Client::Bare.cycle(1), Client::Claude);
    }
}
