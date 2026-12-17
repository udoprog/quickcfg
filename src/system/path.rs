use crate::{
    Dirs, Facts, environment as e,
    error::{Error, Message},
    state::FileKind,
    system::SystemInput,
    template::Template,
    unit::{SetUserPath, SystemUnit},
    user_path::{self, UserPath},
};
use because::Context as _;
use std::fmt;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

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

    /// Write the `PATH` environment files for the directories which exist on
    /// Linux, or set the user's `Path` to include them on Windows.
    pub fn apply<E>(&self, input: SystemInput<E>) -> Result<Vec<SystemUnit>, Error>
    where
        E: Copy + e::Environment,
    {
        if let Some(user_path) = user_path::system() {
            return self.apply_user_path(input, user_path);
        }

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

        let dirs = dirs.context(Message::MissingBaseDirs)?;

        let mut entries = Vec::new();

        for path in &self.paths {
            let Some(path) = resolve(path, root, dirs, facts, environment)? else {
                continue;
            };

            if file_system.is_dir(&path) {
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
                input.record_unchanged(&to, FileKind::File, None)?;
            }

            units.extend(new);
        }

        Ok(units)
    }
}

impl Paths {
    /// Plan the user's `Path` in `user_path`: the directories which exist
    /// first, in order, then the entries already in it, without those
    /// recorded as put there by an earlier run.
    fn apply_user_path<E>(
        &self,
        input: SystemInput<E>,
        user_path: Arc<dyn UserPath>,
    ) -> Result<Vec<SystemUnit>, Error>
    where
        E: Copy + e::Environment,
    {
        let SystemInput {
            root,
            dirs,
            facts,
            environment,
            file_system,
            state,
            allocator,
            ..
        } = input;

        let dirs = dirs.context(Message::MissingBaseDirs)?;

        let mut wanted = Vec::<String>::new();

        for path in &self.paths {
            let Some(path) = resolve(path, root, dirs, facts, environment)? else {
                continue;
            };

            if !file_system.is_dir(&path) {
                continue;
            }

            let entry = windows_entry(&path, &dirs.home)?;

            if !wanted.iter().any(|w| same_entry(w, &entry)) {
                wanted.push(entry);
            }
        }

        let recorded = &state.path_entries;

        if wanted.is_empty() && recorded.is_empty() {
            return Ok(Vec::new());
        }

        let old = user_path.get().context(Message::ReadingUserPath)?;

        let Some(new) = user_path_value(old.as_deref(), &wanted, recorded) else {
            return Ok(Vec::new());
        };

        Ok(vec![allocator.unit(SetUserPath {
            user_path,
            old,
            new,
            entries: wanted,
        })])
    }
}

/// The user's `Path` with `wanted` first and then the entries of `current`
/// which are neither wanted nor `recorded`, or `None` if `current` already has
/// exactly those entries. Empty entries are ignored.
fn user_path_value(
    current: Option<&str>,
    wanted: &[String],
    recorded: &[String],
) -> Option<String> {
    let current = current
        .unwrap_or_default()
        .split(';')
        .filter(|e| !e.is_empty())
        .collect::<Vec<_>>();

    let mut new = wanted.iter().map(String::as_str).collect::<Vec<_>>();

    for &entry in &current {
        let ours = wanted.iter().chain(recorded).any(|e| same_entry(e, entry));

        if !ours {
            new.push(entry);
        }
    }

    if new == current {
        return None;
    }

    Some(new.join(";"))
}

/// Whether two `Path` entries name the same directory, as Windows compares
/// them: ignoring ASCII case and trailing backslashes.
fn same_entry(a: &str, b: &str) -> bool {
    a.trim_end_matches('\\')
        .eq_ignore_ascii_case(b.trim_end_matches('\\'))
}

/// Format a directory as an entry of the user's `Path` on Windows, writing one
/// under the home directory as `%USERPROFILE%\<rest>`.
fn windows_entry(path: &Path, home: &Path) -> Result<String, Error> {
    let Ok(rest) = path.strip_prefix(home) else {
        return Ok(windows_text(path, path)?.to_owned());
    };

    let mut entry = String::from("%USERPROFILE%");

    for component in rest.components() {
        let Component::Normal(component) = component else {
            continue;
        };

        entry.push('\\');
        entry.push_str(windows_text(Path::new(component), path)?);
    }

    Ok(entry)
}

/// `part` of `path` as text, refusing characters which would be expanded,
/// split the entry or end up quoted in the user's `Path`.
fn windows_text<'a>(part: &'a Path, path: &Path) -> Result<&'a str, Error> {
    let Some(text) = part.to_str() else {
        return Err(Message::NotUtf8(path.to_owned()).into());
    };

    if let Some(c) = text.chars().find(|c| matches!(c, ';' | '%' | '"' | '\n')) {
        return Err(Message::UnsupportedCharacter {
            c,
            path: path.display().to_string(),
        }
        .into());
    }

    Ok(text)
}

/// Resolve a path, using one which starts with `/` or is absolute, such as
/// `C:\tools` on Windows, as it is.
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
    let resolving = || Message::Resolving(path.to_string());

    if !path.has_protocol()
        && let Some(path) = path.as_string(facts, environment).with_context(resolving)?
        && (path.starts_with('/') || Path::new(&path).is_absolute())
    {
        return Ok(Some(PathBuf::from(path)));
    }

    path.as_path(root, Some(dirs), facts, environment)
        .with_context(resolving)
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
        return Err(Message::NotUtf8(path.to_owned()).into());
    };

    if let Some(c) = text
        .chars()
        .find(|c| matches!(c, '"' | '$' | '`' | '\\' | ':' | '\n'))
    {
        return Err(Message::UnsupportedCharacter {
            c,
            path: text.to_owned(),
        }
        .into());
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

#[cfg(test)]
mod tests;
