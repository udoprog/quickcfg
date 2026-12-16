use crate::{
    Dirs, Facts, environment as e, system::SystemInput, template::Template, unit::SystemUnit,
};
use anyhow::{Error, anyhow, bail};
use std::fmt;
use std::path::{Path, PathBuf};

/// Where the systemd user environment picks up `PATH`.
const ENVIRONMENT_D: &str = "environment.d/00-paths.conf";
/// Where a Plasma session picks up `PATH`.
const PLASMA_ENV: &str = "plasma-workspace/env/00-paths.sh";

system_struct! {
    #[doc = "Adds the directories which exist to the user's `PATH`."]
    Paths {
        #[doc="Directories to add, in order."]
        pub paths: Vec<Template>,
    }
}

impl Paths {
    system_defaults!(translate);

    /// Write the `PATH` environment files for the directories which exist.
    pub fn apply<E>(&self, input: SystemInput<E>) -> Result<Vec<SystemUnit>, Error>
    where
        E: Copy + e::Environment,
    {
        if !cfg!(target_os = "linux") {
            return Ok(Vec::new());
        }

        let SystemInput {
            root,
            dirs,
            facts,
            environment,
            file_system,
            ..
        } = input;

        let dirs = dirs.ok_or_else(|| anyhow!("Base directories are required"))?;

        let mut entries = Vec::new();

        for path in &self.paths {
            let Some(path) = resolve(path, root, dirs, facts, environment)? else {
                continue;
            };

            if path.is_dir() {
                entries.push(entry(&path, &dirs.home)?);
            }
        }

        if entries.is_empty() {
            return Ok(Vec::new());
        }

        let entries = entries.join(":");

        let files = [
            (ENVIRONMENT_D, format!("PATH={entries}:$PATH\n")),
            (PLASMA_ENV, format!("export PATH=\"{entries}:$PATH\"\n")),
        ];

        let mut units = Vec::new();

        for (file, content) in files {
            let to = dirs.config.join(file);
            let new = file_system.write_file(&to, content.into_bytes())?;

            if new.is_empty() {
                input.record_unchanged(&to)?;
            }

            units.extend(new);
        }

        Ok(units)
    }
}

/// Resolve a path, using one which starts with `/` as it is.
fn resolve<E>(
    path: &Template,
    root: &Path,
    dirs: &Dirs,
    facts: &Facts,
    environment: E,
) -> Result<Option<PathBuf>, Error>
where
    E: Copy + e::Environment,
{
    if !path.has_protocol()
        && let Some(path) = path.as_string(facts, environment)?
        && path.starts_with('/')
    {
        return Ok(Some(PathBuf::from(path)));
    }

    path.as_path(root, Some(dirs), facts, environment)
}

/// Format a directory as a `PATH` entry, writing one under the home directory
/// as `$HOME/<rest>`.
fn entry(path: &Path, home: &Path) -> Result<String, Error> {
    let entry = match path.strip_prefix(home) {
        Ok(rest) if rest.as_os_str().is_empty() => String::from("$HOME"),
        Ok(rest) => format!("$HOME/{}", text(rest)?),
        Err(_) => text(path)?.to_owned(),
    };

    Ok(entry)
}

/// The path as text, refusing characters which would be expanded, end the
/// quoted value or split the entry when written into `PATH`.
fn text(path: &Path) -> Result<&str, Error> {
    let Some(text) = path.to_str() else {
        bail!("Path is not valid UTF-8: {}", path.display());
    };

    if let Some(c) = text
        .chars()
        .find(|c| matches!(c, '"' | '$' | '`' | '\\' | ':' | '\n'))
    {
        bail!("Path contains unsupported character {c:?}: {text}");
    }

    Ok(text)
}

impl fmt::Display for Paths {
    fn fmt(&self, fmt: &mut fmt::Formatter) -> fmt::Result {
        write!(fmt, "add to PATH:")?;

        for path in &self.paths {
            write!(fmt, " `{path}`")?;
        }

        Ok(())
    }
}
