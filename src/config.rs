//! Model for configuration file.
use crate::error::{Message, Result};
use crate::{system::System, template::Template};
use because::Context as _;
use serde::{Deserialize, Deserializer};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;
use terrarium::Filesystem;

/// The configuration file in the configuration root.
pub const CONFIG: &str = "quickcfg.toml";
/// The YAML configuration file `qc migrate` converts.
pub(crate) const YAML_CONFIG: &str = "quickcfg.yml";

/// Default git refresh in seconds.
const DEFAULT_GIT_REFRESH_SECONDS: u64 = 3600 * 24 * 3;
/// Refresh package state every hour, unless changed.
const DEFAULT_PACKAGE_REFRESH_SECONDS: u64 = 3600;

/// Configuration model.
#[derive(Deserialize, Debug, PartialEq, Eq)]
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
    /// The configuration file to edit in `root` of `fs`.
    pub fn edit_path(fs: &Filesystem, root: &Path) -> Result<PathBuf> {
        let path = root.join(CONFIG);

        if !fs.is_file(&path) && fs.is_file(root.join(YAML_CONFIG)) {
            return Err(Message::YamlConfiguration.into());
        }

        Ok(path)
    }

    /// Load the configuration in `root` of `fs`.
    ///
    /// It is an error if there is none. Taken as empty, everything which was
    /// written would be removed.
    pub(crate) fn load_from(fs: &Filesystem, root: &Path) -> Result<Config> {
        Self::load_with(|name| match fs.read_to_string(root.join(name)) {
            Ok(s) => Ok(Some(s)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        })
        .with_context(|| Message::LoadingConfiguration(root.to_owned()))?
        .with_context(|| Message::MissingConfiguration(root.join(CONFIG)))
    }

    /// Load the configuration, `None` if there is none, reading files in the
    /// configuration root with `read`.
    fn load_with(read: impl Fn(&str) -> io::Result<Option<String>>) -> Result<Option<Config>> {
        let read = |name: &str| read(name).with_context(|| Message::Reading(PathBuf::from(name)));

        let Some(source) = read(CONFIG)? else {
            if read(YAML_CONFIG)?.is_some() {
                return Err(Message::YamlConfiguration.into());
            }

            return Ok(None);
        };

        Self::parse(&source).map(Some)
    }

    /// Parse the configuration from TOML.
    pub fn parse(source: &str) -> Result<Config> {
        let config: Config =
            toml::from_str(source).with_context(|| Message::ParsingToml(PathBuf::from(CONFIG)))?;

        for entry in &config.hierarchy {
            let entry = entry.to_string();

            if entry.ends_with(".yml") || entry.ends_with(".yaml") {
                return Err(Message::YamlHierarchyEntry(entry).into());
            }
        }

        Ok(config)
    }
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
    use crate::error::Result;
    use std::collections::HashMap;
    use std::io;
    use terrarium::{Filesystem, Memory};

    fn load(files: &[(&str, &str)]) -> Result<Option<Config>> {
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
    fn yaml_config_is_not_edited() {
        let fs = Filesystem::from(Memory::new());
        let root = fs.current_dir().unwrap();
        let path = root.join("quickcfg.toml");
        assert_eq!(Config::edit_path(&fs, &root).unwrap(), path);

        fs.write(root.join("quickcfg.yml"), "").unwrap();
        let error = Config::edit_path(&fs, &root).unwrap_err().to_string();
        assert!(error.contains("qc migrate"), "{error}");

        fs.write(&path, "").unwrap();
        assert_eq!(Config::edit_path(&fs, &root).unwrap(), path);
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
