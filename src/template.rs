//! Model for template variables.
use crate::environment::Environment;
use crate::error::{Message, Result};
use because::Context as _;
use directories::BaseDirs;
use relative_path::{RelativePath, RelativePathBuf};
use serde::de;
use std::fmt;
use std::path::{Component, Path, PathBuf};

pub(crate) mod handlebars;
pub(crate) mod jinja;

/// A loaded template string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Template {
    parts: Vec<Part>,
}

impl fmt::Display for Template {
    fn fmt(&self, fmt: &mut fmt::Formatter) -> fmt::Result {
        use self::Part::*;

        for part in &self.parts {
            match *part {
                Protocol(ref proto) => write!(fmt, "{proto}://")?,
                Static(ref string) => string.fmt(fmt)?,
                Variable(ref var) => write!(fmt, "{{{var}}}")?,
                Environ(ref env) => write!(fmt, "${env}")?,
            }
        }

        Ok(())
    }
}

/// A single part in a template string.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Part {
    /// Protocol part.
    Protocol(String),
    /// Static string.
    Static(String),
    /// A variable that should be looked up.
    Variable(String),
    /// An environment variable.
    Environ(String),
}

/// The protocols a path can start with.
#[derive(Clone, Copy)]
enum Scheme {
    Qc,
    /// `home://<path>`, short for `qc://home/<path>`.
    Home,
}

/// The directories which `qc://<what>` can refer to.
#[derive(Debug, Clone)]
pub struct Dirs {
    pub home: PathBuf,
    pub bin: Option<PathBuf>,
    pub data: PathBuf,
    pub cache: PathBuf,
    pub config: PathBuf,
}

impl Dirs {
    fn get(&self, what: &str) -> Result<&Path> {
        let dir = match what {
            "home" => Some(self.home.as_path()),
            "bin" => self.bin.as_deref(),
            "data" => Some(self.data.as_path()),
            "cache" => Some(self.cache.as_path()),
            "config" => Some(self.config.as_path()),
            what => return Err(Message::UnknownDirectory(what.to_owned()).into()),
        };

        dir.with_context(|| Message::MissingDirectory(what.to_owned()))
    }

    /// The path a `qc://<what>/<path>` URI refers to.
    pub(crate) fn resolve(&self, uri: &str) -> Option<PathBuf> {
        let rest = uri.strip_prefix("qc://")?;
        let (what, rest) = rest.split_once('/').unwrap_or((rest, ""));
        let mut path = self.get(what).ok()?.to_owned();
        path.extend(rest.split('/').filter(|part| !part.is_empty()));
        Some(path)
    }

    /// The `qc://<what>/<path>` URI of a path by the innermost directory it is
    /// in, or the path itself if it is in none of them. `None` if it is not
    /// UTF-8.
    pub fn uri(&self, path: &Path) -> Option<String> {
        // Home goes last, so that it is only used when nothing else is as
        // deep.
        let dirs = [
            ("config", Some(&self.config)),
            ("cache", Some(&self.cache)),
            ("data", Some(&self.data)),
            ("bin", self.bin.as_ref()),
            ("home", Some(&self.home)),
        ];

        let mut found = None::<(usize, String)>;

        for (what, dir) in dirs {
            let Some(rest) = dir.and_then(|dir| path.strip_prefix(dir).ok()) else {
                continue;
            };

            let parts = rest
                .components()
                .map(|c| match c {
                    Component::Normal(part) => part.to_str(),
                    _ => None,
                })
                .collect::<Option<Vec<_>>>();

            let Some(parts) = parts else {
                continue;
            };

            if found
                .as_ref()
                .is_some_and(|(depth, _)| *depth <= parts.len())
            {
                continue;
            }

            let mut uri = format!("qc://{what}");

            for part in &parts {
                uri.push('/');
                uri.push_str(part);
            }

            found = Some((parts.len(), uri));
        }

        match found {
            Some((_, uri)) => Some(uri),
            None => path.to_str().map(str::to_owned),
        }
    }
}

impl From<&BaseDirs> for Dirs {
    fn from(base_dirs: &BaseDirs) -> Self {
        Self {
            home: base_dirs.home_dir().to_owned(),
            bin: base_dirs.executable_dir().map(Path::to_owned),
            data: base_dirs.data_dir().to_owned(),
            cache: base_dirs.cache_dir().to_owned(),
            config: base_dirs.config_dir().to_owned(),
        }
    }
}

/// Trait to access variables.
pub trait Vars {
    /// Access a variable used for expansion.
    fn get(&self, k: &str) -> Option<&str>;
}

impl Template {
    /// Parse a template string, with variables delimited with `{var}`.
    pub fn parse(input: &str) -> Result<Template> {
        let mut parts = Vec::new();

        let mut rest = input;

        if let Some((proto, tail)) = input.split_once("://") {
            parts.push(Part::Protocol(proto.to_string()));
            rest = tail;
        }

        // Both delimiters are single bytes, so splitting around them is always on a char boundary.
        while let Some(index) = rest.find(['{', '$']) {
            let (head, tail) = rest
                .split_at_checked(index)
                .context(Message::TemplateIndex)?;
            let tail = tail.get(1..).context(Message::TemplateIndex)?;

            if !head.is_empty() {
                parts.push(Part::Static(head.to_string()));
            }

            if rest.get(index..).is_some_and(|s| s.starts_with('{')) {
                let Some(end) = tail.find('}') else {
                    return Err(Message::UnclosedVariable.into());
                };

                let (name, after) = tail.split_at_checked(end).context(Message::TemplateIndex)?;

                if name.is_empty() {
                    return Err(Message::EmptyVariable.into());
                }

                parts.push(Part::Variable(name.to_string()));
                rest = after.get(1..).context(Message::TemplateIndex)?;
            } else {
                let end = tail
                    .find(|c: char| !(c.is_uppercase() || c == '_'))
                    .unwrap_or(tail.len());

                let (name, after) = tail.split_at_checked(end).context(Message::TemplateIndex)?;

                if name.is_empty() {
                    return Err(Message::EmptyEnvironmentVariable.into());
                }

                parts.push(Part::Environ(name.to_string()));
                rest = after;
            }
        }

        if !rest.is_empty() {
            parts.push(Part::Static(rest.to_string()));
        }

        Ok(Template { parts })
    }

    /// Test if the template starts with a protocol, like `qc://`.
    pub fn has_protocol(&self) -> bool {
        matches!(self.parts.first(), Some(Part::Protocol(..)))
    }

    /// Render as a relative path buffer.
    pub fn as_relative_path(
        &self,
        vars: impl Vars,
        environment: impl Environment,
    ) -> Result<Option<RelativePathBuf>> {
        let protocol = |_: &str| Err(Message::RelativeProtocol.into());

        let value = match self.render(vars, environment, protocol)? {
            Some(value) => value,
            None => return Ok(None),
        };

        Ok(Some(RelativePathBuf::from(value)))
    }

    /// Render as a path.
    ///
    /// A path starting with `qc://<what>/` is relative to one of the user's
    /// directories rather than to `root`.
    pub fn as_path(
        &self,
        root: &Path,
        dirs: Option<&Dirs>,
        vars: impl Vars,
        environment: impl Environment,
    ) -> Result<Option<PathBuf>> {
        let mut scheme = None;

        let protocol = |proto: &str| {
            scheme = Some(match proto {
                "qc" => Scheme::Qc,
                "home" => Scheme::Home,
                proto => return Err(Message::UnsupportedProtocol(proto.to_owned()).into()),
            });

            Ok(())
        };

        let value = match self.render(vars, environment, protocol)? {
            Some(value) => value,
            None => return Ok(None),
        };

        let (base, path) = match scheme {
            None => (root, value.as_str()),
            Some(scheme) => {
                let (what, path) = match scheme {
                    Scheme::Home => ("home", value.as_str()),
                    Scheme::Qc => value.split_once('/').unwrap_or((value.as_str(), "")),
                };

                let dirs = dirs.with_context(|| Message::MissingBaseDirsFor(what.to_owned()))?;

                (dirs.get(what)?, path)
            }
        };

        Ok(Some(RelativePath::new(path).to_path(base)))
    }

    /// Simplified to render as string.
    pub fn as_string(
        &self,
        vars: impl Vars,
        environment: impl Environment,
    ) -> Result<Option<String>> {
        self.render(vars, environment, |_| Ok(()))
    }

    /// The template's static text, with `None` where a variable or environment
    /// variable is substituted. `None` for a template with a protocol.
    pub(crate) fn pattern(&self) -> Option<Vec<Option<&str>>> {
        self.parts
            .iter()
            .map(|part| match part {
                Part::Protocol(..) => None,
                Part::Static(s) => Some(Some(s.as_str())),
                Part::Variable(..) | Part::Environ(..) => Some(None),
            })
            .collect()
    }

    /// Render the template variable.
    fn render(
        &self,
        vars: impl Vars,
        environment: impl Environment,
        mut protocol: impl FnMut(&str) -> Result<()>,
    ) -> Result<Option<String>> {
        use self::Part::*;

        let mut out = String::new();

        for part in &self.parts {
            match *part {
                Protocol(ref proto) => protocol(proto)?,
                Static(ref s) => out.push_str(s),
                Variable(ref var) => match vars.get(var) {
                    Some(value) => out.push_str(value),
                    None => return Ok(None),
                },
                Environ(ref environ) => match environment.var(environ)? {
                    Some(value) => out.push_str(&value),
                    None => return Ok(None),
                },
            }
        }

        Ok(Some(out))
    }
}

impl<'de> de::Deserialize<'de> for Template {
    fn deserialize<D>(deserializer: D) -> Result<Template, D::Error>
    where
        D: de::Deserializer<'de>,
    {
        let s = String::deserialize(deserializer)?;
        Template::parse(s.as_str()).map_err(|e| de::Error::custom(e.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use self::Part::*;
    use super::{Dirs, Part, Template};
    use crate::error::Result;
    use crate::facts::Facts;
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};

    fn dirs(bin: Option<&'static str>) -> Dirs {
        Dirs {
            home: PathBuf::from("/h"),
            bin: bin.map(PathBuf::from),
            data: PathBuf::from("/data"),
            cache: PathBuf::from("/cache"),
            config: PathBuf::from("/config"),
        }
    }

    fn resolve(input: &str, dirs: Option<&Dirs>) -> Result<Option<PathBuf>> {
        let facts = Facts::new(vec![("what".to_string(), "data".to_string())]);
        let environment: HashMap<String, String> = HashMap::new();
        Template::parse(input)?.as_path(Path::new("/root"), dirs, &facts, &environment)
    }

    #[track_caller]
    fn fails(input: &str, dirs: Option<&Dirs>, expected: &str) {
        let error = resolve(input, dirs).unwrap_err().to_string();
        assert!(error.contains(expected), "{input}: {error}");
    }

    #[test]
    fn test_parse_trailing_variable() {
        let t = Template::parse("db/{distro}").unwrap();

        assert_eq!(
            t.parts,
            vec![Static("db/".to_string()), Variable("distro".to_string())]
        );

        let facts = Facts::new(vec![("distro".to_string(), "fedora".to_string())]);
        let environment: HashMap<String, String> = HashMap::new();

        assert_eq!(
            t.render(&facts, &environment, |_| Ok(())).unwrap(),
            Some("db/fedora".to_string())
        );
    }

    #[test]
    fn test_parse_adjacent() {
        let t = Template::parse("$HOME{distro}$USER").unwrap();

        assert_eq!(
            t.parts,
            vec![
                Environ("HOME".to_string()),
                Variable("distro".to_string()),
                Environ("USER".to_string()),
            ]
        );
    }

    #[test]
    fn test_parse_errors() {
        assert!(Template::parse("a/{}/b}").is_err());
        assert!(Template::parse("{").is_err());
        assert!(Template::parse("{abc").is_err());
        assert!(Template::parse("$").is_err());
        assert!(Template::parse("é/{é}$X").is_ok());
    }

    #[test]
    fn test_parse_template() {
        let t = Template::parse("home://root/{foo}/$HOME/bar.yaml").unwrap();

        assert_eq!(
            t.parts,
            vec![
                Protocol("home".to_string()),
                Static("root/".to_string()),
                Variable("foo".to_string()),
                Static("/".to_string()),
                Environ("HOME".to_string()),
                Static("/bar.yaml".to_string()),
            ]
        );

        let facts = Facts::new(vec![("foo".to_string(), "baz".to_string())]);

        let mut environment = HashMap::new();
        environment.insert("HOME".to_string(), "home".to_string());

        assert_eq!(
            t.render(&facts, &environment, |_| Ok(())).unwrap(),
            Some("root/baz/home/bar.yaml".to_string())
        );
    }

    #[test]
    fn test_qc_directories() {
        let dirs = dirs(Some("/bin"));

        for (input, expected) in [
            ("a/b", "/root/a/b"),
            ("qc://home", "/h"),
            ("qc://home/", "/h"),
            ("qc://home/a/b", "/h/a/b"),
            ("qc://bin/a", "/bin/a"),
            ("qc://data/a", "/data/a"),
            ("qc://cache/a", "/cache/a"),
            ("qc://config/a", "/config/a"),
            ("qc://{what}/a", "/data/a"),
            ("home://", "/h"),
            ("home://.vimrc", "/h/.vimrc"),
            ("home://data/a", "/h/data/a"),
        ] {
            assert_eq!(
                resolve(input, Some(&dirs)).unwrap(),
                Some(PathBuf::from(expected)),
                "{input}"
            );
        }

        assert_eq!(resolve("qc://home/{missing}", Some(&dirs)).unwrap(), None);
    }

    #[test]
    fn test_qc_errors() {
        let dirs = dirs(None);

        fails("qc://nope/a", Some(&dirs), "unknown directory `qc://nope`");
        fails("qc://", Some(&dirs), "unknown directory `qc://`");
        fails("qc://bin/a", Some(&dirs), "no directory for `qc://bin`");
        fails("qc://data/a", None, "required for `qc://data`");
        fails("file://a", Some(&dirs), "unsupported protocol `file`");
    }

    #[test]
    fn test_uri() {
        let nested = Dirs {
            home: PathBuf::from("/h"),
            bin: Some(PathBuf::from("/h/.local/bin")),
            data: PathBuf::from("/h/.local/share"),
            cache: PathBuf::from("/h/.cache"),
            config: PathBuf::from("/h/.config"),
        };

        for (dirs, path, expected) in [
            (&nested, "/h", "qc://home"),
            (&nested, "/h/.vimrc", "qc://home/.vimrc"),
            (&nested, "/h/.local/bin/a", "qc://bin/a"),
            (&nested, "/h/.local/share/a/b", "qc://data/a/b"),
            (&nested, "/h/.cache/a", "qc://cache/a"),
            (&nested, "/h/.config/a", "qc://config/a"),
            // Only whole components are the same.
            (&nested, "/h/.configs/a", "qc://home/.configs/a"),
            (&nested, "/etc/a", "/etc/a"),
            (&nested, "/h/.config/../a", "/h/.config/../a"),
            (&dirs(None), "/bin/a", "/bin/a"),
            (&dirs(Some("/bin")), "/bin/a", "qc://bin/a"),
        ] {
            let uri = dirs.uri(Path::new(path)).unwrap();
            assert_eq!(uri, expected, "{path}");

            // `/etc/a` is not absolute on Windows, which needs a drive.
            if uri.starts_with("qc://") {
                assert_eq!(
                    resolve(&uri, Some(dirs)).unwrap(),
                    Some(PathBuf::from(path)),
                    "{uri}"
                );
            }
        }

        // With everything in one place, home is used last.
        let shared = Dirs {
            home: PathBuf::from("/h"),
            bin: None,
            data: PathBuf::from("/h"),
            cache: PathBuf::from("/h"),
            config: PathBuf::from("/h"),
        };

        assert_eq!(shared.uri(Path::new("/h/a")).unwrap(), "qc://config/a");
    }
}
