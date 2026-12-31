//! Inference providers for agents (`mbox provider`), kept in
//! `[providers.<name>]` in multibox.toml with their type.
//!
//! A provider's API key is only kept in the OpenShell provider of the same
//! name, whose type is a profile from `providers/` named after the
//! provider type (imported as needed). OpenShell puts the key into the
//! agent's requests to the provider's endpoints, so it never enters the
//! sandbox.

use std::collections::HashSet;
use std::fmt;

use anyhow::{Context, Result, bail};

use crate::argv;
use crate::config::Config;
use crate::exec::{find_exe, run};
use crate::openshell;
use crate::paths::Dirs;
use crate::project::is_valid_slug;
use crate::sandbox::registry;
use crate::secret::read_secret;

const MAX_PROVIDER_NAME_LEN: usize = 40;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProviderType {
    AnthropicApiKey,
    OpenaiApiKey,
    RedhatEnmaas,
}

impl ProviderType {
    pub const ALL: [ProviderType; 3] = [
        ProviderType::AnthropicApiKey,
        ProviderType::OpenaiApiKey,
        ProviderType::RedhatEnmaas,
    ];

    /// The type's name, in the configuration and as the OpenShell profile's
    /// id.
    pub fn as_str(self) -> &'static str {
        match self {
            ProviderType::AnthropicApiKey => "anthropic-api-key",
            ProviderType::OpenaiApiKey => "openai-api-key",
            ProviderType::RedhatEnmaas => "redhat-enmaas",
        }
    }

    pub fn parse(name: &str) -> Option<ProviderType> {
        Self::ALL.into_iter().find(|t| t.as_str() == name)
    }

    fn profile(self) -> &'static str {
        match self {
            ProviderType::AnthropicApiKey => include_str!("../providers/anthropic-api-key.yaml"),
            ProviderType::OpenaiApiKey => include_str!("../providers/openai-api-key.yaml"),
            ProviderType::RedhatEnmaas => include_str!("../providers/redhat-enmaas.yaml"),
        }
    }

    /// What the key is, for prompts and messages.
    fn key_description(self) -> &'static str {
        match self {
            ProviderType::AnthropicApiKey => "Anthropic API key",
            ProviderType::OpenaiApiKey => "OpenAI API key",
            ProviderType::RedhatEnmaas => "EnMaas API key",
        }
    }

    /// The environment variable that `--from-existing` reads the key from.
    pub fn env_var(self) -> &'static str {
        match self {
            ProviderType::AnthropicApiKey => "ANTHROPIC_API_KEY",
            ProviderType::OpenaiApiKey => "OPENAI_API_KEY",
            ProviderType::RedhatEnmaas => "ENMAAS_KEY",
        }
    }

    /// The OpenShell provider's credentials, which all hold the key.
    /// EnMaas takes its key as a bearer token (OpenAI-style API) and as
    /// x-api-key (Anthropic API), and OpenShell only puts a credential where
    /// its profile says, so the profile has one credential for each.
    fn credentials(self) -> &'static [&'static str] {
        match self {
            ProviderType::AnthropicApiKey => &["ANTHROPIC_API_KEY"],
            ProviderType::OpenaiApiKey => &["OPENAI_API_KEY"],
            ProviderType::RedhatEnmaas => &["ENMAAS_KEY", "ENMAAS_ANTHROPIC_KEY"],
        }
    }
}

impl fmt::Display for ProviderType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

fn validate_name(name: &str) -> Result<()> {
    if !is_valid_slug(name) || name.len() > MAX_PROVIDER_NAME_LEN {
        bail!(
            "Invalid provider name '{name}': use up to {MAX_PROVIDER_NAME_LEN} lowercase \
             letters, digits and '-' (not at the start or end)"
        );
    }
    Ok(())
}

/// The type of provider `name`, from the configuration.
pub fn configured_type(config: &Config, name: &str) -> Result<ProviderType> {
    let value = config
        .provider_type(name)
        .with_context(|| format!("No provider '{name}' (see 'mbox provider list')"))?;
    ProviderType::parse(&value).with_context(|| {
        format!("Provider '{name}' has an unknown type '{value}' in the configuration")
    })
}

/// The key for a provider of type `ty`: from its environment variable
/// (looked up with `env`) if `from_existing`, otherwise asked for.
fn read_key(
    ty: ProviderType,
    from_existing: bool,
    env: impl Fn(&str) -> Option<String>,
) -> Result<String> {
    if from_existing {
        let var = ty.env_var();
        return match env(var).map(|v| v.trim().to_string()) {
            Some(key) if !key.is_empty() => Ok(key),
            _ => bail!("--from-existing: {var} is not set"),
        };
    }
    read_secret(&format!("{}: ", ty.key_description()))
}

fn env_var(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

/// Store `key` in OpenShell provider `name`, creating it if needed.
fn store_key(openshell: &std::path::Path, name: &str, ty: ProviderType, key: &str) -> Result<bool> {
    openshell::ensure_profile(openshell, ty.as_str(), ty.profile())?;
    let credentials: Vec<(&str, &str)> = ty.credentials().iter().map(|c| (*c, key)).collect();
    openshell::store_credentials(openshell, name, ty.as_str(), &credentials)
}

/// `mbox provider create`
pub fn create(dirs: &Dirs, name: &str, ty: ProviderType, from_existing: bool) -> Result<()> {
    validate_name(name)?;
    let mut config = Config::load(dirs)?;
    if config.provider_type(name).is_some() {
        bail!("Provider '{name}' already exists");
    }
    let openshell = find_exe("openshell")?;
    if openshell::provider_names(&openshell)?.contains(name) {
        bail!(
            "OpenShell already has a provider named '{name}', which mbox didn't create; choose \
             another name, or delete it with: openshell provider delete {name}"
        );
    }
    let key = read_key(ty, from_existing, env_var)?;
    store_key(&openshell, name, ty, &key)?;
    config.set_provider(name, ty.as_str());
    config.save()?;
    eprintln!("Created provider '{name}' ({ty})");
    Ok(())
}

/// `mbox provider list`
pub fn list(dirs: &Dirs) -> Result<()> {
    let config = Config::load(dirs)?;
    let names = config.provider_names();
    if names.is_empty() {
        eprintln!("No providers; create one with 'mbox provider create'");
        return Ok(());
    }
    // Whether each one's OpenShell provider exists, if that can be found
    // out: without it, sandboxes can't be created with the provider.
    let existing: Option<HashSet<String>> = find_exe("openshell")
        .ok()
        .and_then(|o| openshell::provider_names(&o).ok());
    let mut rows = vec![["NAME".to_string(), "TYPE".into(), "STATUS".into()]];
    for name in names {
        let ty = config.provider_type(&name).unwrap_or_default();
        let status = match &existing {
            Some(e) if e.contains(&name) => "ok".to_string(),
            Some(_) => format!(
                "OpenShell provider missing; recreate it with 'mbox provider set-credentials {name}'"
            ),
            None => String::new(),
        };
        rows.push([name, ty, status]);
    }
    crate::list::print_table(&rows);
    Ok(())
}

/// `mbox provider set-credentials`: replace the key in the provider's
/// OpenShell provider, creating it if it's missing.
pub fn set_credentials(dirs: &Dirs, name: &str, from_existing: bool) -> Result<()> {
    let ty = configured_type(&Config::load(dirs)?, name)?;
    let openshell = find_exe("openshell")?;
    let key = read_key(ty, from_existing, env_var)?;
    let created = store_key(&openshell, name, ty, &key)?;
    eprintln!(
        "{} OpenShell provider '{name}'",
        if created { "Created" } else { "Updated" }
    );
    Ok(())
}

/// Fail, naming them, if any `agents` or `sandboxes` use `what` (e.g.
/// "Provider 'enmaas'"): deleting it would leave them broken.
pub fn refuse_if_used(what: &str, agents: &[String], sandboxes: &[String]) -> Result<()> {
    let mut users = vec![];
    for (names, one, many) in [
        (agents, "agent", "agents"),
        (sandboxes, "sandbox", "sandboxes"),
    ] {
        match names.len() {
            0 => {}
            1 => users.push(format!("{one} {}", names[0])),
            _ => users.push(format!("{many} {}", names.join(", "))),
        }
    }
    if users.is_empty() {
        return Ok(());
    }
    let hint = if sandboxes.is_empty() {
        ""
    } else {
        " ('openshell sandbox delete <name>' deletes a sandbox)"
    };
    bail!(
        "{what} is used by {}; delete {} first{hint}",
        users.join(" and "),
        if agents.len() + sandboxes.len() == 1 {
            "it"
        } else {
            "them"
        }
    )
}

/// `mbox provider delete`: the configuration and the OpenShell provider.
/// Refused while an agent or a sandbox uses the provider.
pub fn delete(dirs: &Dirs, name: &str) -> Result<()> {
    let mut config = Config::load(dirs)?;
    if config.provider_type(name).is_none() {
        bail!("No provider '{name}'");
    }
    let agents: Vec<String> = config
        .agents()
        .into_iter()
        .filter(|a| a.provider.as_deref() == Some(name))
        .map(|a| a.name)
        .collect();
    let sandboxes = registry::sandboxes_using(dirs, |u| u.provider.as_deref() == Some(name))?;
    refuse_if_used(&format!("Provider '{name}'"), &agents, &sandboxes)?;
    let openshell = find_exe("openshell")?;
    if openshell::provider_names(&openshell)?.contains(name) {
        run(&argv![&openshell, "provider", "delete", name])?;
    }
    config.remove_provider(name);
    config.save()?;
    eprintln!("Deleted provider '{name}'");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::test_dirs;

    #[test]
    fn types() {
        for ty in ProviderType::ALL {
            assert_eq!(ProviderType::parse(ty.as_str()), Some(ty));
            // The profile's id is the type's name.
            assert!(
                ty.profile().starts_with(&format!("id: {ty}\n")),
                "{ty}'s profile has another id"
            );
            // The profile has the credentials that are stored.
            for credential in ty.credentials() {
                assert!(
                    ty.profile().contains(&format!("env_vars: [{credential}]")),
                    "{ty}'s profile lacks {credential}"
                );
            }
        }
        assert_eq!(ProviderType::parse("enmaas"), None);
    }

    #[test]
    fn names() {
        assert!(validate_name("anthropic").is_ok());
        assert!(validate_name("Anthropic").is_err());
        assert!(validate_name("-a").is_err());
        assert!(validate_name(&"a".repeat(41)).is_err());
    }

    #[test]
    fn keys_from_the_environment() {
        let env = |var: &str| (var == "ENMAAS_KEY").then(|| " k \n".to_string());
        assert_eq!(
            read_key(ProviderType::RedhatEnmaas, true, env).unwrap(),
            "k"
        );
        let err = read_key(ProviderType::AnthropicApiKey, true, env).unwrap_err();
        assert!(
            err.to_string().contains("ANTHROPIC_API_KEY is not set"),
            "{err}"
        );
        let empty = |_: &str| Some(String::new());
        assert!(read_key(ProviderType::OpenaiApiKey, true, empty).is_err());
    }

    #[test]
    fn configured_types() {
        let (_tmp, dirs) = test_dirs();
        let mut config = Config::load(&dirs).unwrap();
        config.set_provider("a", "anthropic-api-key");
        config.set_provider("old", "enmaas");
        assert_eq!(
            configured_type(&config, "a").unwrap(),
            ProviderType::AnthropicApiKey
        );
        assert!(
            configured_type(&config, "old")
                .unwrap_err()
                .to_string()
                .contains("unknown type")
        );
        assert!(
            configured_type(&config, "nope")
                .unwrap_err()
                .to_string()
                .contains("No provider")
        );
    }

    #[test]
    fn refusals() {
        let names = |n: &[&str]| -> Vec<String> { n.iter().map(|s| s.to_string()).collect() };
        let refusal = |agents: &[&str], sandboxes: &[&str]| {
            refuse_if_used("Provider 'p'", &names(agents), &names(sandboxes))
                .err()
                .map(|e| e.to_string())
        };
        assert_eq!(refusal(&[], &[]), None);
        assert_eq!(
            refusal(&["a"], &[]).unwrap(),
            "Provider 'p' is used by agent a; delete it first"
        );
        assert_eq!(
            refusal(&["a", "b"], &["s"]).unwrap(),
            "Provider 'p' is used by agents a, b and sandbox s; delete them first \
             ('openshell sandbox delete <name>' deletes a sandbox)"
        );
        assert!(
            refusal(&[], &["s", "t"])
                .unwrap()
                .contains("by sandboxes s, t; delete them")
        );
    }
}
