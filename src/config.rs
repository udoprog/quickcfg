//! Model for configuration file.
use crate::{system::System, template::Template};
use anyhow::{Context as _, Error, Result, anyhow, bail};
use serde::{Deserialize, Deserializer};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The configuration file in the configuration root.
pub const CONFIG: &str = "quickcfg.toml";
/// The YAML configuration file `qc migrate` converts.
const YAML_CONFIG: &str = "quickcfg.yml";

/// Default git refresh in seconds.
const DEFAULT_GIT_REFRESH_SECONDS: u64 = 3600 * 24 * 3;
/// Refresh package state every hour, unless changed.
const DEFAULT_PACKAGE_REFRESH_SECONDS: u64 = 3600;

/// Configuration model.
#[derive(Deserialize, Default, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// The interval at which we check for git refresh.
    #[serde(default = "default_git_refresh", deserialize_with = "human_duration")]
    pub git_refresh: Duration,

    /// The interval at which we check for packages.
    #[serde(
        default = "default_package_refresh",
        deserialize_with = "human_duration"
    )]
    pub package_refresh: Duration,

    /// The hierarchy at which we load `Data` from.
    pub hierarchy: Vec<Template>,
    /// The systems to apply.
    pub systems: Vec<System>,
}

impl Config {
    /// The configuration file to edit in `root`.
    pub fn edit_path(root: &Path) -> Result<PathBuf> {
        let path = root.join(CONFIG);

        if !path.is_file() && root.join(YAML_CONFIG).is_file() {
            return Err(yaml_config());
        }

        Ok(path)
    }

    /// Load the configuration in `root`, `None` if it has none.
    pub fn load(root: &Path) -> Result<Option<Config>> {
        Self::load_with(|name| match fs::read_to_string(root.join(name)) {
            Ok(s) => Ok(Some(s)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        })
        .with_context(|| anyhow!("Failed to load configuration in {}", root.display()))
    }

    /// Load the configuration, reading files in the configuration root with
    /// `read`.
    fn load_with(read: impl Fn(&str) -> io::Result<Option<String>>) -> Result<Option<Config>> {
        let Some(source) = read(CONFIG).with_context(|| anyhow!("Failed to read {CONFIG}"))? else {
            if read(YAML_CONFIG)?.is_some() {
                return Err(yaml_config());
            }

            return Ok(None);
        };

        Self::parse(&source)
            .with_context(|| anyhow!("{CONFIG}: invalid configuration"))
            .map(Some)
    }

    /// Parse the configuration from TOML.
    pub fn parse(source: &str) -> Result<Config> {
        let config: Config = toml::from_str(source)?;

        for entry in &config.hierarchy {
            let entry = entry.to_string();

            if entry.ends_with(".yml") || entry.ends_with(".yaml") {
                bail!(
                    "Hierarchy entry `{entry}` names a YAML file, but the hierarchy is now read \
                     as TOML. Run `qc migrate` to convert it"
                );
            }
        }

        Ok(config)
    }
}

fn yaml_config() -> Error {
    anyhow!(
        "Found {YAML_CONFIG} but no {CONFIG}: the configuration is now read as TOML. \
         Run `qc migrate` to convert it, or `qc sync` (or `git pull`) if the repository was \
         converted elsewhere"
    )
}

/// Return default git refresh in seconds.
fn default_git_refresh() -> Duration {
    Duration::from_secs(DEFAULT_GIT_REFRESH_SECONDS)
}

/// Return default package refresh in seconds.
fn default_package_refresh() -> Duration {
    Duration::from_secs(DEFAULT_PACKAGE_REFRESH_SECONDS)
}

/// Parse a human duration.
pub fn human_duration<'de, D>(deserializer: D) -> Result<Duration, D::Error>
where
    D: Deserializer<'de>,
{
    let string = String::deserialize(deserializer)?;
    humantime::parse_duration(&string).map_err(serde::de::Error::custom)
}

#[cfg(test)]
mod tests {
    use super::Config;
    use std::collections::HashMap;
    use std::io;

    fn load(files: &[(&str, &str)]) -> anyhow::Result<Option<Config>> {
        let files = files.iter().copied().collect::<HashMap<_, _>>();
        Config::load_with(|name| Ok::<_, io::Error>(files.get(name).map(|s| s.to_string())))
    }

    #[test]
    fn reads_toml() {
        let config = load(&[(
            "quickcfg.toml",
            "git_refresh = \"1d\"\nhierarchy = [\"db/{distro}.toml\"]\n\n\
             [[systems]]\ntype = \"copy-dir\"\nfrom = \"home\"\nto = \"qc://home\"\ntemplates = true\n",
        )])
        .unwrap()
        .unwrap();

        assert_eq!(config.git_refresh.as_secs(), 3600 * 24);
        assert_eq!(config.hierarchy.len(), 1);
        assert_eq!(config.systems.len(), 1);
    }

    #[test]
    fn missing_config() {
        assert!(load(&[]).unwrap().is_none());
    }

    #[test]
    fn yaml_config_points_at_migrate() {
        let error = load(&[("quickcfg.yml", "hierarchy: []\nsystems: []\n")])
            .unwrap_err()
            .to_string();
        assert!(error.contains("quickcfg.yml"), "{error}");
        assert!(error.contains("qc migrate"), "{error}");
        assert!(error.contains("qc sync"), "{error}");
    }

    #[test]
    fn toml_wins_over_yaml() {
        let config = load(&[
            ("quickcfg.toml", "hierarchy = []\nsystems = []\n"),
            ("quickcfg.yml", "not: [valid"),
        ]);
        assert!(config.unwrap().is_some());
    }

    #[test]
    fn yaml_hierarchy_points_at_migrate() {
        for entry in ["db/common.yml", "db/{distro}.yaml"] {
            let source = format!("hierarchy = [\"secrets.toml\", \"{entry}\"]\nsystems = []\n");
            let error = format!("{:#}", load(&[("quickcfg.toml", &source)]).unwrap_err());
            assert!(error.contains(entry), "{error}");
            assert!(error.contains("qc migrate"), "{error}");
        }
    }
}
