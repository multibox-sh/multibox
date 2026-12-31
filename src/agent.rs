//! Agents (`mbox agent`), kept in `[agents.<name>]` in multibox.toml: an
//! agent type, and the inference provider it uses.

use std::fmt;

use anyhow::{Context, Result, bail};

use crate::config::{AgentConfig, Config};
use crate::paths::Dirs;
use crate::project::is_valid_slug;
use crate::provider::{self, ProviderType};
use crate::sandbox::registry;

const MAX_AGENT_NAME_LEN: usize = 40;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentType {
    ClaudeCode,
    Codex,
}

impl AgentType {
    pub const ALL: [AgentType; 2] = [AgentType::ClaudeCode, AgentType::Codex];

    /// The type's name, in the configuration, image names and the sandbox's
    /// environment.
    pub fn as_str(self) -> &'static str {
        match self {
            AgentType::ClaudeCode => "claude-code",
            AgentType::Codex => "codex",
        }
    }

    pub fn parse(name: &str) -> Option<AgentType> {
        Self::ALL.into_iter().find(|t| t.as_str() == name)
    }

    /// The feature that installs the agent.
    pub fn feature(self) -> &'static str {
        match self {
            AgentType::ClaudeCode => "agent:claude-code",
            AgentType::Codex => "agent:codex",
        }
    }

    /// Network policy entries for the agent's own login (a Claude or
    /// ChatGPT subscription), for sandboxes whose agent has no provider.
    /// They aren't part of the agent's feature, so that a sandbox with a
    /// provider doesn't get them, and its image is the same either way.
    ///
    /// The login's browser steps happen on the user's machine. In the
    /// sandbox, the agent exchanges the code for tokens, refreshes them, and
    /// (Codex) sends its requests to ChatGPT's backend.
    pub fn login_policy(self) -> &'static str {
        match self {
            // Claude Code's login uses platform.claude.com, which it needs
            // with any provider too, so its feature allows it.
            AgentType::ClaudeCode => "",
            // codex login --device-auth, and the ChatGPT backend
            // (chatgpt.com/backend-api/codex) that a ChatGPT login uses
            // instead of api.openai.com. /usr/local/bin/codex is a link to
            // the installer's binary, which is what OpenShell matches.
            AgentType::Codex => {
                r#"  codex_login:
    name: codex-login
    endpoints:
      - { host: auth.openai.com, port: 443 }
      - { host: chatgpt.com, port: 443 }
    binaries:
      - { path: /usr/local/bin/codex }
      - { path: /usr/local/lib/codex/** }
"#
            }
        }
    }

    fn display_name(self) -> &'static str {
        match self {
            AgentType::ClaudeCode => "Claude Code",
            AgentType::Codex => "Codex",
        }
    }

    /// Whether the agent can use a provider of type `ty` (the entrypoint
    /// knows how to set it up).
    pub fn supports(self, ty: ProviderType) -> bool {
        matches!(
            (self, ty),
            (AgentType::ClaudeCode, ProviderType::AnthropicApiKey)
                | (AgentType::Codex, ProviderType::OpenaiApiKey)
                | (_, ProviderType::RedhatEnmaas)
        )
    }
}

impl fmt::Display for AgentType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// An agent's inference provider.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentProvider {
    pub name: String,
    pub provider_type: ProviderType,
}

/// An agent, with its provider's type looked up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Agent {
    pub name: String,
    pub agent_type: AgentType,
    pub provider: Option<AgentProvider>,
}

/// Check that `agent_type` can use provider `name` (if given), and look up
/// its type.
fn check_provider(
    config: &Config,
    agent_type: AgentType,
    name: Option<&str>,
) -> Result<Option<AgentProvider>> {
    let Some(name) = name else {
        return Ok(None);
    };
    let provider_type = provider::configured_type(config, name)?;
    if !agent_type.supports(provider_type) {
        bail!(
            "{} can't use provider '{name}' ({provider_type})",
            agent_type.display_name()
        );
    }
    Ok(Some(AgentProvider {
        name: name.into(),
        provider_type,
    }))
}

fn from_config(config: &Config, agent: &AgentConfig) -> Result<Agent> {
    let name = &agent.name;
    let agent_type = AgentType::parse(&agent.agent_type).with_context(|| {
        format!(
            "Agent '{name}' has an unknown type '{}' in the configuration",
            agent.agent_type
        )
    })?;
    let provider = check_provider(config, agent_type, agent.provider.as_deref())
        .with_context(|| format!("Agent '{name}'"))?;
    Ok(Agent {
        name: name.clone(),
        agent_type,
        provider,
    })
}

/// Agent `name`, from the configuration.
pub fn resolve(config: &Config, name: &str) -> Result<Agent> {
    let agent = config
        .agent(name)
        .with_context(|| format!("Unknown agent '{name}' (see 'mbox agent list')"))?;
    from_config(config, &agent)
}

/// The agents that can be used, in the order they're configured.
pub fn usable(config: &Config) -> Vec<Agent> {
    config
        .agents()
        .iter()
        .filter_map(|a| from_config(config, a).ok())
        .collect()
}

fn validate_name(name: &str) -> Result<()> {
    if !is_valid_slug(name) || name.len() > MAX_AGENT_NAME_LEN {
        bail!(
            "Invalid agent name '{name}': use up to {MAX_AGENT_NAME_LEN} lowercase letters, \
             digits and '-' (not at the start or end)"
        );
    }
    Ok(())
}

/// `mbox agent create`
pub fn create(
    dirs: &Dirs,
    name: &str,
    agent_type: AgentType,
    provider: Option<&str>,
) -> Result<()> {
    validate_name(name)?;
    let mut config = Config::load(dirs)?;
    if config.agent(name).is_some() {
        bail!("Agent '{name}' already exists");
    }
    check_provider(&config, agent_type, provider)?;
    config.set_agent(&AgentConfig {
        name: name.into(),
        agent_type: agent_type.as_str().into(),
        provider: provider.map(str::to_string),
    });
    config.save()?;
    match provider {
        Some(p) => eprintln!("Created agent '{name}' ({agent_type}, using provider '{p}')"),
        None => eprintln!("Created agent '{name}' ({agent_type}, logging in to its own account)"),
    }
    Ok(())
}

/// `mbox agent list`
pub fn list(dirs: &Dirs) -> Result<()> {
    let agents = Config::load(dirs)?.agents();
    if agents.is_empty() {
        eprintln!("No agents; create one with 'mbox agent create'");
        return Ok(());
    }
    let mut rows = vec![["NAME".to_string(), "TYPE".into(), "PROVIDER".into()]];
    for a in agents {
        let provider = a.provider.unwrap_or_else(|| "(own login)".into());
        rows.push([a.name, a.agent_type, provider]);
    }
    crate::list::print_table(&rows);
    Ok(())
}

/// `mbox agent delete`, refused while a sandbox uses the agent.
pub fn delete(dirs: &Dirs, name: &str) -> Result<()> {
    let mut config = Config::load(dirs)?;
    if config.agent(name).is_none() {
        bail!("No agent '{name}'");
    }
    let sandboxes = registry::sandboxes_using(dirs, |u| u.agent.as_deref() == Some(name))?;
    provider::refuse_if_used(&format!("Agent '{name}'"), &[], &sandboxes)?;
    config.remove_agent(name);
    config.save()?;
    eprintln!("Deleted agent '{name}'");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::test_dirs;

    fn config_with_providers(dirs: &Dirs) -> Config {
        let mut config = Config::load(dirs).unwrap();
        config.set_provider("anthropic", "anthropic-api-key");
        config.set_provider("enmaas", "redhat-enmaas");
        config.save().unwrap();
        config
    }

    #[test]
    fn types() {
        for ty in AgentType::ALL {
            assert_eq!(AgentType::parse(ty.as_str()), Some(ty));
            crate::feature::validate(&[ty.feature()]).unwrap();
            // Every agent can use some provider.
            assert!(ProviderType::ALL.iter().any(|&p| ty.supports(p)));
        }
        assert!(AgentType::ClaudeCode.supports(ProviderType::RedhatEnmaas));
        assert!(!AgentType::Codex.supports(ProviderType::AnthropicApiKey));
        assert!(!AgentType::ClaudeCode.supports(ProviderType::OpenaiApiKey));
    }

    #[test]
    fn create_list_delete() {
        let (_tmp, dirs) = test_dirs();
        config_with_providers(&dirs);
        create(&dirs, "claude", AgentType::ClaudeCode, Some("anthropic")).unwrap();
        create(&dirs, "codex", AgentType::Codex, Some("enmaas")).unwrap();
        assert!(create(&dirs, "claude", AgentType::Codex, Some("enmaas")).is_err());
        assert!(create(&dirs, "Bad", AgentType::Codex, Some("enmaas")).is_err());
        // Without a provider, the agent logs in itself.
        create(&dirs, "sub", AgentType::Codex, None).unwrap();
        let err = create(&dirs, "x", AgentType::Codex, Some("anthropic")).unwrap_err();
        assert!(err.to_string().contains("Codex can't use"), "{err}");
        let err = create(&dirs, "x", AgentType::Codex, Some("nope")).unwrap_err();
        assert!(err.to_string().contains("No provider 'nope'"), "{err}");

        let config = Config::load(&dirs).unwrap();
        assert_eq!(
            resolve(&config, "claude").unwrap(),
            Agent {
                name: "claude".into(),
                agent_type: AgentType::ClaudeCode,
                provider: Some(AgentProvider {
                    name: "anthropic".into(),
                    provider_type: ProviderType::AnthropicApiKey,
                }),
            }
        );
        assert!(resolve(&config, "nope").is_err());
        assert_eq!(resolve(&config, "sub").unwrap().provider, None);

        // A provider an agent uses isn't deleted.
        let err = provider::delete(&dirs, "enmaas").unwrap_err();
        assert_eq!(
            err.to_string(),
            "Provider 'enmaas' is used by agent codex; delete it first"
        );

        delete(&dirs, "codex").unwrap();
        assert!(delete(&dirs, "codex").is_err());
        assert_eq!(
            Config::load(&dirs).unwrap().agent_names(),
            ["claude", "sub"]
        );
    }

    #[test]
    fn broken_agents() {
        let (_tmp, dirs) = test_dirs();
        let mut config = config_with_providers(&dirs);
        let agent = |name: &str, ty: &str, provider: &str| AgentConfig {
            name: name.into(),
            agent_type: ty.into(),
            provider: Some(provider.into()),
        };
        config.set_agent(&agent("ok", "codex", "enmaas"));
        config.set_agent(&agent("old", "claude", "enmaas"));
        config.set_agent(&agent("gone", "codex", "deleted"));
        config.set_agent(&agent("wrong", "codex", "anthropic"));
        let names: Vec<String> = usable(&config).into_iter().map(|a| a.name).collect();
        assert_eq!(names, ["ok"]);
        for (name, problem) in [
            ("old", "unknown type"),
            ("gone", "No provider 'deleted'"),
            ("wrong", "can't use"),
        ] {
            let err = format!("{:#}", resolve(&config, name).unwrap_err());
            assert!(err.contains(problem), "{err}");
        }
    }
}
