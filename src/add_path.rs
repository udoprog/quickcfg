//! Add directories to the `path` system in quickcfg.toml, and commit it.

use because::Context as _;
use fanfare::Scope;
use nondestructive::toml::{self, Entry, Table, TableMut};
use std::io;
use std::path::{Component, Path, PathBuf};
use terrarium::Filesystem;

use crate::Config;
use crate::config::{CONFIG, YAML_CONFIG};
use crate::error::{Cause, Message, Result};
use crate::file_system;
use crate::git::Git;

/// How the home directory is written in quickcfg.toml.
const HOME: &str = "qc://home";

/// The operating systems an `only-for` system can be limited to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Os {
    Linux,
    Macos,
    Windows,
    /// Both Linux and macOS.
    Unix,
}

impl Os {
    fn as_str(self) -> &'static str {
        match self {
            Os::Linux => "linux",
            Os::Macos => "macos",
            Os::Windows => "windows",
            Os::Unix => "unix",
        }
    }
}

/// What [`run`] is asked to do.
pub struct AddPath<'a> {
    pub fs: &'a dyn Filesystem,
    pub git: &'a dyn Git,
    pub root: &'a Path,
    pub home: &'a Path,
    pub os: Option<Os>,
    pub dirs: &'a [PathBuf],
    pub scope: &'a Scope,
}

/// Add directories to the `path` system for `os` in quickcfg.toml and commit
/// the file alone.
///
/// Refuses to do anything if quickcfg.toml has uncommitted changes. Nothing is
/// written if every directory is already listed.
pub fn run(add: AddPath<'_>) -> Result<()> {
    let AddPath {
        fs,
        git,
        root,
        home,
        os,
        dirs,
        scope,
    } = add;

    let cwd = fs.current_dir().context(Message::CurrentDirectory)?;

    let entries = dirs
        .iter()
        .map(|dir| entry(dir, &cwd, home))
        .collect::<Result<Vec<_>>>()?;

    if git.changes()?.iter().any(|path| path == CONFIG) {
        return Err(Message::UncommittedConfiguration(root.join(CONFIG)).into());
    }

    let path = root.join(CONFIG);

    let source = match fs.read_to_string(&path) {
        Ok(source) => source,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            // Never start a new quickcfg.toml beside one still in YAML.
            if fs.metadata(&root.join(YAML_CONFIG)).is_ok() {
                return Err(Message::YamlConfiguration.into());
            }

            // `hierarchy` is required.
            String::from("hierarchy = []\n")
        }
        Err(e) => return Err(e).with_context(|| Message::Reading(path.clone())),
    };

    let edited = edit(&source, os, &entries).with_context(|| Message::Editing(path.clone()))?;

    for entry in &edited.skipped {
        scope.note(format_args!("{} is already listed", display(entry)));
    }

    if edited.added.is_empty() {
        scope.note("nothing to add");
        return Ok(());
    }

    Config::parse(&edited.text)?;

    file_system::write(fs, &path, edited.text.as_bytes())
        .with_context(|| Message::Writing(path.clone()))?;

    let message = message(&edited.added, os);
    git.commit(&[CONFIG], &message)?;

    scope.note(format_args!("committed: {message}"));
    scope.hint("run `qc sync` to push it, and `qc` to apply it");
    Ok(())
}

/// The commit message for adding `added`.
fn message(added: &[String], os: Option<Os>) -> String {
    let added = added
        .iter()
        .map(|entry| display(entry))
        .collect::<Vec<_>>()
        .join(", ");

    match os {
        Some(os) => format!("Add {added} to PATH on {}", os.as_str()),
        None => format!("Add {added} to PATH"),
    }
}

/// An entry as `~/<path>` if it is in the home directory.
fn display(entry: &str) -> String {
    if entry == HOME {
        return String::from("~");
    }

    match entry
        .strip_prefix(HOME)
        .and_then(|rest| rest.strip_prefix('/'))
    {
        Some(rest) => format!("~/{rest}"),
        None => entry.to_owned(),
    }
}

/// How `dir` is written as an entry of `paths`.
///
/// A relative directory is taken from `cwd`, and one in `home` is written as
/// `qc://home/<path>`. A leading `~` is the home directory.
fn entry(dir: &Path, cwd: &Path, home: &Path) -> Result<String> {
    let mut components = dir.components();

    let dir = match components.next() {
        Some(Component::Normal(first)) if first == "~" => home.join(components.as_path()),
        _ if dir.is_absolute() => dir.to_owned(),
        _ => cwd.join(dir),
    };

    let dir = normalize(&dir);

    let entry = match dir.strip_prefix(home) {
        Ok(rest) => {
            let mut entry = String::from(HOME);

            for part in rest.components() {
                let part = part
                    .as_os_str()
                    .to_str()
                    .with_context(|| Message::NotUtf8(dir.clone()))?;

                entry.push('/');
                entry.push_str(part);
            }

            entry
        }
        Err(_) => dir
            .to_str()
            .with_context(|| Message::NotUtf8(dir.clone()))?
            .to_owned(),
    };

    // Paths in quickcfg.toml are templates, with no way to escape what they
    // expand.
    if entry.contains(['$', '{']) {
        return Err(Message::PathTemplate(entry).into());
    }

    Ok(entry)
}

/// Remove `.` and resolve `..` without looking at the filesystem.
fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();

    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            component => out.push(component),
        }
    }

    out
}

/// The outcome of [`edit`].
#[derive(Debug)]
struct Edited {
    text: String,
    added: Vec<String>,
    skipped: Vec<String>,
}

/// A system to add.
enum New<'a> {
    Path(&'a [String]),
    OnlyFor(Os, &'a [String]),
}

/// Add `entries` to the first top-level `path` system in `source`, or to the
/// first one in the first `only-for` system for `os`, adding the systems
/// which are missing.
fn edit(source: &str, os: Option<Os>, entries: &[String]) -> Result<Edited, Cause> {
    let mut unique = Vec::<String>::new();

    for entry in entries {
        if !unique.iter().any(|u| same(u, entry)) {
            unique.push(entry.clone());
        }
    }

    let mut doc = toml::from_slice(source)?;
    let mut root = doc.as_mut().into_table_mut().context(Message::NotATable)?;

    let mut container = match os {
        None => root,
        Some(os) => {
            let only_for = position(root.as_ref(), |system| {
                is_type(system, "only-for")
                    && system.get("os").and_then(|v| v.as_str()) == Some(os.as_str())
            })?;

            match only_for {
                Some(index) => system_mut(root, index)?,
                None => {
                    add_system(&mut root, &New::OnlyFor(os, &unique))?;
                    return Ok(Edited {
                        text: doc.to_string(),
                        added: unique,
                        skipped: Vec::new(),
                    });
                }
            }
        }
    };

    let Some(index) = position(container.as_ref(), |system| is_type(system, "path"))? else {
        add_system(&mut container, &New::Path(&unique))?;

        return Ok(Edited {
            text: doc.to_string(),
            added: unique,
            skipped: Vec::new(),
        });
    };

    let mut system = system_mut(container, index)?;

    let listed = match system.as_ref().get("paths") {
        Some(paths) => paths
            .as_array()
            .context(Message::NotAList(String::from("paths")))?
            .iter()
            .filter_map(|v| v.as_str())
            .map(str::to_owned)
            .collect(),
        None => Vec::new(),
    };

    let (skipped, added): (Vec<_>, Vec<_>) = unique
        .into_iter()
        .partition(|entry| listed.iter().any(|l| same(l, entry)));

    if !added.is_empty() {
        if !system.as_ref().contains_key("paths") {
            system.insert_array("paths");
        }

        let mut paths = system
            .get_into_mut("paths")
            .and_then(|v| v.into_array_mut())
            .context(Message::NotAList(String::from("paths")))?;

        for entry in &added {
            paths.push_string(entry);
        }
    }

    Ok(Edited {
        text: doc.to_string(),
        added,
        skipped,
    })
}

/// Test if two entries name the same directory, as far as can be told without
/// resolving them.
fn same(a: &str, b: &str) -> bool {
    fn normal(entry: &str) -> String {
        let entry = match entry.strip_prefix("home://") {
            Some(rest) => format!("{HOME}/{rest}"),
            None => entry.to_owned(),
        };

        match entry.trim_end_matches('/') {
            "" => entry,
            trimmed => trimmed.to_owned(),
        }
    }

    normal(a) == normal(b)
}

fn is_type(system: Table<'_>, ty: &str) -> bool {
    system.get("type").and_then(|v| v.as_str()) == Some(ty)
}

/// The index of the first system in the `systems` of `table` which matches
/// `filter`.
fn position(table: Table<'_>, filter: impl Fn(Table<'_>) -> bool) -> Result<Option<usize>, Cause> {
    let Some(systems) = table.get("systems") else {
        return Ok(None);
    };

    let systems = systems
        .as_array()
        .context(Message::NotAList(String::from("systems")))?;

    Ok(systems
        .iter()
        .position(|system| system.as_table().is_some_and(&filter)))
}

/// The system at `index` in the `systems` of `table`.
fn system_mut(table: TableMut<'_>, index: usize) -> Result<TableMut<'_>, Cause> {
    let system = table
        .get_into_mut("systems")
        .and_then(|v| v.into_array_mut())
        .and_then(|v| v.get_into_mut(index))
        .and_then(|v| v.into_table_mut())
        .context(Message::NotATable)?;

    Ok(system)
}

/// Add a system to the end of the `systems` of `table`.
fn add_system(table: &mut TableMut<'_>, system: &New<'_>) -> Result<(), Cause> {
    if table.as_ref().contains_key("systems") {
        let mut systems = table
            .get_mut("systems")
            .and_then(|v| v.into_array_mut())
            .context(Message::NotAList(String::from("systems")))?;

        return fill(&mut systems.push_table(), system);
    }

    table.insert_entry("systems", &systems_entry(system)?)?;
    Ok(())
}

/// Write `system` into the empty `table`.
fn fill(table: &mut TableMut<'_>, system: &New<'_>) -> Result<(), Cause> {
    match *system {
        New::Path(entries) => {
            table.insert_string("type", "path");
            let mut paths = table.insert_array("paths");

            for entry in entries {
                paths.push_string(entry);
            }
        }
        New::OnlyFor(os, entries) => {
            table.insert_string("type", "only-for");
            table.insert_string("os", os.as_str());
            table.insert_entry("systems", &systems_entry(&New::Path(entries))?)?;
        }
    }

    Ok(())
}

/// A `systems` entry holding only `system`, written as `[[systems]]`.
///
/// An array of tables can't be made from nothing, so it is written in a
/// document of its own and inserted from there.
fn systems_entry(system: &New<'_>) -> Result<Entry, Cause> {
    let mut doc = toml::from_slice("[[systems]]\n")?;
    let root = doc.as_mut().into_table_mut().context(Message::NotATable)?;
    fill(&mut system_mut(root, 0)?, system)?;

    let entry = doc
        .as_ref()
        .as_table()
        .and_then(|t| t.copy_entry("systems"))
        .context(Message::NotATable)?;

    Ok(entry)
}

#[cfg(test)]
mod tests;
