//! The specification of a sandbox to create.

use std::collections::HashSet;

use crate::agent::{Agent, AgentType};
pub use crate::config::Repo;
use crate::feature;

/// https://github.com/ai-openshell/openshell/issues/4631
pub const MAX_NAME_LEN: usize = 19;

/// What image names say for a sandbox without an agent, or without a
/// repository.
pub const IMAGE_NONE: &str = "none";

/// True if `slug` is usable as a task name / git branch / sandbox suffix.
pub fn is_valid_slug(slug: &str) -> bool {
    !slug.is_empty()
        && slug
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !slug.starts_with('-')
        && !slug.ends_with('-')
}

/// What to create: repository, task slug and agent.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Spec {
    /// The repository's name, as given.
    pub project: String,
    /// The repository's configuration, once found (see [`Spec::resolve`]).
    pub repo: Option<Repo>,
    /// A sandbox without a repository (`--no-repo`), named just `slug`.
    pub no_repo: bool,
    pub slug: String,
    /// The agent's name, as given.
    pub agent_name: String,
    /// The agent, once found (see [`Spec::resolve`]).
    pub agent: Option<Agent>,
    /// A sandbox without an agent (`--no-agent`), running a shell.
    pub no_agent: bool,
    /// Features beyond the project's, the defaults and the agent's.
    pub features: Vec<String>,
    /// Leave out [`feature::DEFAULT_FEATURES`].
    pub no_default_features: bool,
}

impl Spec {
    /// Look up [`Spec::project`] among `repos`, and [`Spec::agent_name`]
    /// among `agents`.
    pub fn resolve(&mut self, repos: &[Repo], agents: &[Agent]) {
        self.repo = repos.iter().find(|r| r.name == self.project).cloned();
        self.agent = agents.iter().find(|a| a.name == self.agent_name).cloned();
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

    /// The agent, or None without an agent.
    pub fn chosen_agent(&self) -> Option<&Agent> {
        self.agent.as_ref().filter(|_| !self.no_agent)
    }

    /// The agent's type, or None without an agent.
    pub fn agent_type(&self) -> Option<AgentType> {
        self.chosen_agent().map(|a| a.agent_type)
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
        if !self.no_agent && self.agent.is_none() {
            return Some(if self.agent_name.is_empty() {
                "Choose an agent (see 'mbox agent list'), or --no-agent".into()
            } else {
                format!(
                    "Unknown agent '{}' (see 'mbox agent list')",
                    self.agent_name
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
        if let Some(t) = self.agent_type() {
            names.push(t.feature().into());
        }
        names.extend(self.features.iter().cloned());
        names
    }

    /// The sandbox's features, in the order they're applied.
    pub fn features(&self) -> anyhow::Result<Vec<&'static feature::Feature>> {
        feature::resolve(&self.feature_names())
    }

    /// The name of the sandbox's image: `mbox-<repo>-<agent type>`, with
    /// `none` for no repository or no agent. The image only depends on the
    /// agent's type, not its provider.
    pub fn image_name(&self) -> String {
        let agent = self.agent_type().map_or(IMAGE_NONE, AgentType::as_str);
        let repo = if self.no_repo {
            IMAGE_NONE
        } else {
            &self.project
        };
        format!("mbox-{repo}-{agent}")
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

/// A Claude Code agent using EnMaas, for tests.
#[cfg(test)]
pub fn test_agent() -> Agent {
    Agent {
        name: "claude".into(),
        agent_type: AgentType::ClaudeCode,
        provider: Some(crate::agent::AgentProvider {
            name: "enmaas".into(),
            provider_type: crate::provider::ProviderType::RedhatEnmaas,
        }),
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
            agent_name: "claude".into(),
            agent: Some(test_agent()),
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
        s.agent_name = String::new();
        s.resolve(&[test_repo()], &[test_agent()]);
        assert!(s.problem(&none).unwrap().starts_with("Choose an agent"));
        s.agent_name = "nope".into();
        s.resolve(&[test_repo()], &[test_agent()]);
        assert!(s.problem(&none).unwrap().starts_with("Unknown agent"));
        s.agent_name = "claude".into();
        s.project = "nope".into();
        s.resolve(&[test_repo()], &[test_agent()]);
        assert!(s.problem(&none).unwrap().starts_with("Unknown repository"));
        s.project = "linux-mcp-server".into();
        s.resolve(&[test_repo()], &[test_agent()]);
        assert_eq!(s.repo, Some(test_repo()));
        assert_eq!(s.agent, Some(test_agent()));
        assert_eq!(s.problem(&none), None);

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
                "tool:baseutils",
                "tool:make",
                "tool:node",
                "tool:uv",
                "tool:tuicr",
                "agent:claude-code",
                "vm-egress:rhel"
            ]
        );
        assert_eq!(s.image_name(), "mbox-linux-mcp-server-claude-code");
        s.no_agent = true;
        s.no_default_features = true;
        s.features = vec!["tool:rust".into()];
        assert_eq!(
            names(&s),
            ["tool:make", "tool:node", "tool:uv", "tool:rust"]
        );
        assert_eq!(s.image_name(), "mbox-linux-mcp-server-none");
        s.features = vec!["tool:nope".into()];
        assert!(
            s.problem(&HashSet::new())
                .unwrap()
                .contains("Unknown feature")
        );
    }

    #[test]
    fn no_repo_or_agent() {
        let s = Spec {
            no_repo: true,
            no_agent: true,
            slug: "inner-test".into(),
            no_default_features: true,
            ..Spec::default()
        };
        assert_eq!(s.problem(&HashSet::new()), None);
        assert_eq!(s.name(), "inner-test");
        assert_eq!(s.image_name(), "mbox-none-none");
        assert_eq!(s.max_slug(), MAX_NAME_LEN);
        assert_eq!(s.agent_type(), None);
        assert!(s.features().unwrap().is_empty());
        let without = Spec {
            no_repo: false,
            ..s.clone()
        };
        assert!(
            without
                .problem(&HashSet::new())
                .unwrap()
                .contains("--no-repo")
        );
        let without = Spec {
            no_agent: false,
            ..s
        };
        assert!(
            without
                .problem(&HashSet::new())
                .unwrap()
                .contains("--no-agent")
        );
    }
}
