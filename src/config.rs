//! The user configuration file, `~/.config/multibox/multibox.toml`.
//!
//! The file is edited with `toml_edit` so that comments and formatting
//! survive changes made by `mbox`.

use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use toml_edit::{DocumentMut, Item, Key, TableLike, Value};

use crate::paths::{Dirs, write_atomic};

/// Configuration of a VM image (the pointer to the current image file is
/// state, kept separately; see [`crate::vmimage`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VmImageConfig {
    pub description: String,
    pub os: String,
}

/// A repository that sandboxes are created for (`[repos.<name>]`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Repo {
    pub name: String,
    /// The clone URL, e.g. `https://github.com/owner/repo.git`.
    pub url: String,
    /// Prefix for sandbox names (sandbox = `<prefix>-<task>`).
    pub prefix: String,
    /// Features its sandboxes get (see [`crate::feature`]).
    pub features: Vec<String>,
}

pub struct Config {
    path: PathBuf,
    doc: DocumentMut,
}

fn parse_key(key: &str) -> Result<Vec<String>> {
    let keys = Key::parse(key).with_context(|| format!("Invalid key '{key}'"))?;
    if keys.is_empty() {
        bail!("Invalid key '{key}'");
    }
    Ok(keys.iter().map(|k| k.get().to_string()).collect())
}

/// Render a leaf value: strings without quotes, other values as TOML.
fn display_value(value: &Value) -> String {
    match value {
        Value::String(s) => s.value().clone(),
        other => other.clone().decorated("", "").to_string(),
    }
}

impl Config {
    pub fn load(dirs: &Dirs) -> Result<Config> {
        let path = dirs.config_file();
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(e).with_context(|| format!("Can't read {}", path.display())),
        };
        let doc = text
            .parse::<DocumentMut>()
            .with_context(|| format!("Can't parse {}", path.display()))?;
        Ok(Config { path, doc })
    }

    pub fn save(&self) -> Result<()> {
        write_atomic(&self.path, self.doc.to_string().as_bytes())
    }

    fn item(&self, path: &[String]) -> Option<&Item> {
        let mut item = self.doc.as_item();
        for key in path {
            item = item.as_table_like()?.get(key)?;
        }
        Some(item)
    }

    /// Value of the leaf at the dotted `key`, if set.
    pub fn get(&self, key: &str) -> Result<Option<String>> {
        let path = parse_key(key)?;
        match self.item(&path) {
            None | Some(Item::None) => Ok(None),
            Some(Item::Value(v)) => Ok(Some(display_value(v))),
            Some(_) => bail!("'{key}' is a table, not a value"),
        }
    }

    /// Set the leaf at the dotted `key` to the string `value`, creating
    /// tables as needed.
    pub fn set(&mut self, key: &str, value: &str) -> Result<()> {
        let path = parse_key(key)?;
        let (leaf, parents) = path.split_last().unwrap();
        let mut table: &mut dyn TableLike = self.doc.as_table_mut();
        for (i, name) in parents.iter().enumerate() {
            let item = table.entry(name).or_insert_with(|| {
                let mut t = toml_edit::Table::new();
                // Intermediate tables don't need their own [header].
                t.set_implicit(i + 1 < parents.len());
                Item::Table(t)
            });
            table = item
                .as_table_like_mut()
                .with_context(|| format!("'{}' is not a table", path[..=i].join(".")))?;
        }
        if table.get(leaf).is_some_and(|i| !i.is_value()) {
            bail!("'{key}' is a table, not a value");
        }
        table.insert(leaf, toml_edit::value(value));
        Ok(())
    }

    /// Remove the leaf at the dotted `key`, and any tables left empty.
    /// Returns false if it wasn't set.
    pub fn unset(&mut self, key: &str) -> Result<bool> {
        let path = parse_key(key)?;
        if let Some(item) = self.item(&path)
            && !item.is_value()
        {
            bail!("'{key}' is a table, not a value");
        }
        Ok(remove_path(self.doc.as_table_mut(), &path))
    }

    /// The string at `path`; integers etc. are accepted and rendered.
    fn get_path(&self, path: &[&str]) -> Option<String> {
        let path: Vec<String> = path.iter().map(|s| s.to_string()).collect();
        match self.item(&path)? {
            Item::Value(v) => Some(display_value(v)),
            _ => None,
        }
    }

    /// The value at `key`, or an error explaining how to set it.
    pub fn require(&self, key: &str) -> Result<String> {
        let path: Vec<&str> = key.split('.').collect();
        match self.get_path(&path).filter(|v| !v.is_empty()) {
            Some(v) => Ok(v),
            None => bail!("{key} is not set; set it with: mbox config set {key} <value>"),
        }
    }

    /// The non-negative integer at `key` (an integer or a string holding
    /// one), or `default` if unset.
    pub fn get_u64(&self, key: &str, default: u64) -> Result<u64> {
        match self.get(key)? {
            None => Ok(default),
            Some(v) => v
                .parse()
                .with_context(|| format!("{key} must be a non-negative integer, not '{v}'")),
        }
    }

    /// The names of the tables in `[<section>]`, in the order they're
    /// configured.
    fn entry_names(&self, section: &str) -> Vec<String> {
        self.doc
            .get(section)
            .and_then(|i| i.as_table_like())
            .map(|t| t.iter().map(|(k, _)| k.to_string()).collect())
            .unwrap_or_default()
    }

    /// The table `[<section>.<name>]`, created if needed.
    fn entry_mut(&mut self, section: &str, name: &str) -> &mut dyn TableLike {
        self.doc
            .entry(section)
            .or_insert_with(|| {
                let mut t = toml_edit::Table::new();
                t.set_implicit(true);
                Item::Table(t)
            })
            .as_table_like_mut()
            .unwrap_or_else(|| panic!("{section} is not a table"))
            .entry(name)
            .or_insert(toml_edit::table())
            .as_table_like_mut()
            .unwrap_or_else(|| panic!("{section}.{name} is not a table"))
    }

    /// Remove `[<section>.<name>]`, and `[<section>]` if that leaves it
    /// empty. Returns false if it didn't exist.
    fn remove_entry(&mut self, section: &str, name: &str) -> bool {
        let removed = self
            .doc
            .get_mut(section)
            .and_then(|i| i.as_table_like_mut())
            .and_then(|t| t.remove(name))
            .is_some();
        if self
            .doc
            .get(section)
            .and_then(|i| i.as_table_like())
            .is_some_and(|t| t.is_empty())
        {
            self.doc.remove(section);
        }
        removed
    }
}

impl Config {
    pub fn vmimage_names(&self) -> Vec<String> {
        self.entry_names("vmimage")
    }

    pub fn vmimage(&self, name: &str) -> Option<VmImageConfig> {
        self.item(&["vmimage".into(), name.into()])?
            .as_table_like()?;
        Some(VmImageConfig {
            description: self
                .get_path(&["vmimage", name, "description"])
                .unwrap_or_default(),
            os: self.get_path(&["vmimage", name, "os"]).unwrap_or_default(),
        })
    }

    pub fn set_vmimage(&mut self, name: &str, image: &VmImageConfig) {
        let table = self.entry_mut("vmimage", name);
        table.insert("description", toml_edit::value(&image.description));
        table.insert("os", toml_edit::value(&image.os));
    }

    /// Remove an image's configuration; returns false if it didn't exist.
    pub fn remove_vmimage(&mut self, name: &str) -> bool {
        self.remove_entry("vmimage", name)
    }
}

impl Config {
    pub fn repo_names(&self) -> Vec<String> {
        self.entry_names("repos")
    }

    pub fn repo(&self, name: &str) -> Option<Repo> {
        let table = self.item(&["repos".into(), name.into()])?.as_table_like()?;
        let features = table
            .get("features")
            .and_then(|i| i.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        Some(Repo {
            name: name.into(),
            url: self.get_path(&["repos", name, "url"]).unwrap_or_default(),
            prefix: self
                .get_path(&["repos", name, "prefix"])
                .unwrap_or_default(),
            features,
        })
    }

    /// All repositories, in the order they're configured.
    pub fn repos(&self) -> Vec<Repo> {
        self.repo_names()
            .iter()
            .filter_map(|n| self.repo(n))
            .collect()
    }

    /// Add or replace a repository's url, prefix and features (other
    /// settings, like quota overrides, are kept).
    pub fn set_repo(&mut self, repo: &Repo) {
        let table = self.entry_mut("repos", &repo.name);
        table.insert("url", toml_edit::value(&repo.url));
        table.insert("prefix", toml_edit::value(&repo.prefix));
        let features: toml_edit::Array = repo.features.iter().map(String::as_str).collect();
        table.insert("features", toml_edit::value(features));
    }

    /// Remove a repository; returns false if it didn't exist.
    pub fn remove_repo(&mut self, name: &str) -> bool {
        self.remove_entry("repos", name)
    }
}

impl Config {
    /// The names of the inference providers, in the order they're
    /// configured.
    pub fn provider_names(&self) -> Vec<String> {
        self.entry_names("providers")
    }

    /// The type of inference provider `name`, if it exists.
    pub fn provider_type(&self, name: &str) -> Option<String> {
        self.item(&["providers".into(), name.into()])?
            .as_table_like()?;
        Some(
            self.get_path(&["providers", name, "type"])
                .unwrap_or_default(),
        )
    }

    /// Add or replace inference provider `name`.
    pub fn set_provider(&mut self, name: &str, provider_type: &str) {
        self.entry_mut("providers", name)
            .insert("type", toml_edit::value(provider_type));
    }

    /// Remove an inference provider; returns false if it didn't exist.
    pub fn remove_provider(&mut self, name: &str) -> bool {
        self.remove_entry("providers", name)
    }
}

/// An agent (`[agents.<name>]`), as configured.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentConfig {
    pub name: String,
    /// The agent type, e.g. `claude-code` (see [`crate::agent`]).
    pub agent_type: String,
    /// The inference provider it uses, if any.
    pub provider: Option<String>,
}

impl Config {
    /// The names of the agents, in the order they're configured.
    pub fn agent_names(&self) -> Vec<String> {
        self.entry_names("agents")
    }

    pub fn agent(&self, name: &str) -> Option<AgentConfig> {
        self.item(&["agents".into(), name.into()])?
            .as_table_like()?;
        Some(AgentConfig {
            name: name.into(),
            agent_type: self.get_path(&["agents", name, "type"]).unwrap_or_default(),
            provider: self
                .get_path(&["agents", name, "provider"])
                .filter(|p| !p.is_empty()),
        })
    }

    /// All agents, in the order they're configured.
    pub fn agents(&self) -> Vec<AgentConfig> {
        self.agent_names()
            .iter()
            .filter_map(|n| self.agent(n))
            .collect()
    }

    /// Add or replace an agent.
    pub fn set_agent(&mut self, agent: &AgentConfig) {
        let table = self.entry_mut("agents", &agent.name);
        table.insert("type", toml_edit::value(&agent.agent_type));
        match &agent.provider {
            Some(p) => table.insert("provider", toml_edit::value(p)),
            None => table.remove("provider"),
        };
    }

    /// Remove an agent; returns false if it didn't exist.
    pub fn remove_agent(&mut self, name: &str) -> bool {
        self.remove_entry("agents", name)
    }
}

fn remove_path(table: &mut dyn TableLike, path: &[String]) -> bool {
    let (first, rest) = path.split_first().unwrap();
    if rest.is_empty() {
        return table.remove(first).is_some();
    }
    let Some(child) = table.get_mut(first).and_then(|i| i.as_table_like_mut()) else {
        return false;
    };
    let removed = remove_path(child, rest);
    if removed && child.is_empty() {
        table.remove(first);
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::test_dirs;

    fn config(text: &str) -> Config {
        Config {
            path: PathBuf::from("/nonexistent"),
            doc: text.parse().unwrap(),
        }
    }

    #[test]
    fn get_set_unset() {
        let mut c = config("# my settings\n[rhel]\norg_id = 1234 # numeric\n");
        assert_eq!(c.get("rhel.org_id").unwrap().as_deref(), Some("1234"));
        assert_eq!(c.require("rhel.org_id").unwrap(), "1234");
        assert!(
            c.require("rhel.activation_key")
                .unwrap_err()
                .to_string()
                .contains("mbox config set rhel.activation_key")
        );
        c.set("rhel.activation_key", "key").unwrap();
        assert_eq!(
            c.doc.to_string(),
            "# my settings\n[rhel]\norg_id = 1234 # numeric\nactivation_key = \"key\"\n"
        );
        assert!(c.get("rhel").is_err());
        assert!(c.set("rhel", "x").is_err());
        assert!(c.unset("rhel.org_id").unwrap());
        assert!(!c.unset("rhel.org_id").unwrap());
        assert!(c.unset("rhel.activation_key").unwrap());
        // The comment belonged to the [rhel] header, so it goes too.
        assert_eq!(c.doc.to_string(), "");
    }

    #[test]
    fn integers() {
        let c = config("[daemon]\nport = 1234\n[x]\ns = \"56\"\nbad = \"x\"\n");
        assert_eq!(c.get_u64("daemon.port", 1).unwrap(), 1234);
        assert_eq!(c.get_u64("x.s", 1).unwrap(), 56);
        assert_eq!(c.get_u64("x.unset", 7).unwrap(), 7);
        assert!(c.get_u64("x.bad", 1).is_err());
    }

    #[test]
    fn nested_and_quoted() {
        let mut c = config("");
        c.set("vmimage.\"rhel-10.2\".description", "RHEL").unwrap();
        assert_eq!(
            c.doc.to_string(),
            "[vmimage.\"rhel-10.2\"]\ndescription = \"RHEL\"\n"
        );
        assert_eq!(
            c.vmimage("rhel-10.2"),
            Some(VmImageConfig {
                description: "RHEL".into(),
                os: String::new()
            })
        );
        assert!(c.get("a..b").is_err());
    }

    #[test]
    fn repos() {
        let mut c = config(
            "# mine\n[repos.a]\nurl = \"u\"\nprefix = \"p\"\nfeatures = [\"tool:make\"]\n\n[repos.a.sandbox_vms]\nmax_count = 5\n",
        );
        let a = c.repo("a").unwrap();
        assert_eq!(
            a,
            Repo {
                name: "a".into(),
                url: "u".into(),
                prefix: "p".into(),
                features: vec!["tool:make".into()]
            }
        );
        let b = Repo {
            name: "b".into(),
            url: "https://github.com/o/b.git".into(),
            prefix: "bb".into(),
            features: vec![],
        };
        c.set_repo(&b);
        c.set_repo(&Repo {
            features: vec!["tool:uv".into(), "tool:make".into()],
            ..a.clone()
        });
        assert_eq!(c.repo_names(), ["a", "b"]);
        assert_eq!(c.repo("a").unwrap().features, ["tool:uv", "tool:make"]);
        assert_eq!(c.repo("b").unwrap(), b);
        // Quota overrides survive.
        assert_eq!(c.get_u64("repos.a.sandbox_vms.max_count", 3).unwrap(), 5);
        assert!(c.doc.to_string().starts_with("# mine"));
        assert!(c.remove_repo("a"));
        assert!(!c.remove_repo("a"));
        assert!(c.remove_repo("b"));
        assert!(c.repos().is_empty());
        assert!(!c.doc.to_string().contains("repos"));
    }

    #[test]
    fn vmimages() {
        let mut c = config("[rhel]\norg_id = \"1\"\n");
        let image = VmImageConfig {
            description: "RHEL 10.2".into(),
            os: "rhel".into(),
        };
        c.set_vmimage("rhel-10.2", &image);
        c.set_vmimage("rhel-9.8", &image);
        assert_eq!(c.vmimage_names(), ["rhel-10.2", "rhel-9.8"]);
        assert_eq!(c.vmimage("rhel-10.2"), Some(image));
        assert!(c.doc.to_string().contains("[vmimage.\"rhel-10.2\"]\n"));
        assert!(!c.doc.to_string().contains("[vmimage]\n"));
        assert!(c.remove_vmimage("rhel-10.2"));
        assert!(!c.remove_vmimage("rhel-10.2"));
        assert!(c.remove_vmimage("rhel-9.8"));
        assert_eq!(c.doc.to_string(), "[rhel]\norg_id = \"1\"\n");
    }

    #[test]
    fn load_save() {
        let (_tmp, dirs) = test_dirs();
        let mut c = Config::load(&dirs).unwrap();
        c.set("rhel.org_id", "42").unwrap();
        c.save().unwrap();
        let c = Config::load(&dirs).unwrap();
        assert_eq!(c.get("rhel.org_id").unwrap().as_deref(), Some("42"));
    }

    #[test]
    fn providers() {
        let mut c = config("[rhel]\norg_id = \"1\"\n");
        c.set_provider("anthropic", "anthropic-api-key");
        c.set_provider("enmaas", "redhat-enmaas");
        assert_eq!(c.provider_names(), ["anthropic", "enmaas"]);
        assert_eq!(c.provider_type("enmaas").as_deref(), Some("redhat-enmaas"));
        assert_eq!(c.provider_type("nope"), None);
        assert!(
            c.doc
                .to_string()
                .contains("[providers.anthropic]\ntype = \"anthropic-api-key\"\n")
        );
        assert!(c.remove_provider("anthropic"));
        assert!(!c.remove_provider("anthropic"));
        assert!(c.remove_provider("enmaas"));
        assert_eq!(c.doc.to_string(), "[rhel]\norg_id = \"1\"\n");
    }

    #[test]
    fn agents() {
        let mut c = config("");
        let claude = AgentConfig {
            name: "claude".into(),
            agent_type: "claude-code".into(),
            provider: Some("anthropic".into()),
        };
        c.set_agent(&claude);
        c.set_agent(&AgentConfig {
            name: "codex".into(),
            agent_type: "codex".into(),
            provider: None,
        });
        assert_eq!(c.agent_names(), ["claude", "codex"]);
        assert_eq!(c.agent("claude"), Some(claude.clone()));
        assert_eq!(c.agent("codex").unwrap().provider, None);
        assert_eq!(c.agents().len(), 2);
        assert!(
            c.doc
                .to_string()
                .contains("[agents.claude]\ntype = \"claude-code\"\nprovider = \"anthropic\"\n")
        );
        // Replacing an agent can drop its provider.
        c.set_agent(&AgentConfig {
            provider: None,
            ..claude
        });
        assert_eq!(c.agent("claude").unwrap().provider, None);
        assert!(c.remove_agent("claude"));
        assert!(c.remove_agent("codex"));
        assert!(!c.remove_agent("codex"));
        assert_eq!(c.doc.to_string(), "");
    }
}
