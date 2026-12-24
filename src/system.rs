//! Things to do.

use crate::{
    Data, Dirs, Facts, FileSystem, Opts, SystemUnit, Timestamp, UnitAllocator, UnitId,
    environment as e,
    error::{Error, Message},
    packages,
    state::{FileKind, State},
};
use fanfare::Scope;
use serde::Deserialize;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

#[macro_use]
mod macros;
mod copy_dir;
mod download;
mod download_and_run;
mod from_db;
mod git_sync;
mod install;
mod link;
mod link_dir;
mod only_for;
mod path;

use self::copy_dir::CopyDir;
use self::download::Download;
use self::download_and_run::DownloadAndRun;
use self::from_db::FromDb;
use self::git_sync::GitSync;
use self::install::Install;
use self::link::Link;
use self::link_dir::LinkDir;
use self::only_for::OnlyFor;
use self::path::Paths;

/// What should happen after a system has been translated.
pub enum Translation<'a> {
    /// Keep the current system.
    Keep,
    /// Discard the current system.
    Discard,
    /// Expand and discard the current system into the given collection of systems.
    Expand(&'a [System]),
}

macro_rules! system_impl {
    ($($name:ident,)*) => {
        impl System {
            pub fn translate(&self) -> Translation<'_> {
                use self::System::*;

                match self {
                    $($name(system) => system.translate(),)*
                }
            }

            /// Get the id of this system.
            pub fn id(&self) -> Option<&str> {
                use self::System::*;

                match self {
                    $($name(system) => system.id(),)*
                }
            }

            /// Get all things that this system depends on.
            pub fn requires(&self) -> &[String] {
                use self::System::*;

                match self {
                    $($name(system) => system.requires(),)*
                }
            }

            /// Apply changes for this system.
            #[allow(unused)]
            pub fn apply<E>(&self, input: $crate::system::SystemInput<E>)
                -> Result<Vec<$crate::system::SystemUnit>, Error>
            where
                E: Copy + $crate::environment::Environment,
            {
                use self::System::*;

                match self {
                    $($name(system) => system.apply(input),)*
                }
            }
        }

        impl fmt::Display for System {
            fn fmt(&self, fmt: &mut fmt::Formatter) -> fmt::Result {
                match *self {
                    $(
                    System::$name(ref system) => {
                        if let Some(id) = system.id() {
                            write!(fmt, "{}: {}", id, system)
                        } else {
                            system.fmt(fmt)
                        }
                    }
                    )*
                }
            }
        }
    }
}

#[derive(Deserialize, Debug, PartialEq, Eq)]
#[serde(tag = "type")]
pub enum System {
    #[serde(rename = "copy-dir")]
    CopyDir(CopyDir),
    #[serde(rename = "link-dir")]
    LinkDir(LinkDir),
    #[serde(rename = "install")]
    Install(Install),
    #[serde(rename = "download-and-run")]
    DownloadAndRun(DownloadAndRun),
    #[serde(rename = "download")]
    Download(Download),
    #[serde(rename = "link")]
    Link(Link),
    #[serde(rename = "git-sync")]
    GitSync(GitSync),
    #[serde(rename = "only-for")]
    OnlyFor(OnlyFor),
    #[serde(rename = "from-db")]
    FromDb(FromDb),
    #[serde(rename = "path")]
    Paths(Paths),
}

system_impl![
    CopyDir,
    LinkDir,
    Install,
    DownloadAndRun,
    Download,
    Link,
    GitSync,
    OnlyFor,
    FromDb,
    Paths,
];

impl System {
    /// The system's `type:`.
    pub fn kind(&self) -> &'static str {
        match self {
            System::CopyDir(..) => "copy-dir",
            System::LinkDir(..) => "link-dir",
            System::Install(..) => "install",
            System::DownloadAndRun(..) => "download-and-run",
            System::Download(..) => "download",
            System::Link(..) => "link",
            System::GitSync(..) => "git-sync",
            System::OnlyFor(..) => "only-for",
            System::FromDb(..) => "from-db",
            System::Paths(..) => "path",
        }
    }
}

/// The systems to apply in configuration order, with those which stand for
/// others expanded in their place.
pub fn translate(systems: &[System]) -> Vec<&System> {
    let mut out = Vec::with_capacity(systems.len());
    let mut queue = VecDeque::from_iter(systems);

    while let Some(system) = queue.pop_front() {
        match system.translate() {
            Translation::Discard => {}
            Translation::Keep => out.push(system),
            Translation::Expand(systems) => {
                for system in systems.iter().rev() {
                    queue.push_front(system);
                }
            }
        }
    }

    out
}

/// All inputs for a system.
#[derive(Clone, Copy)]
pub struct SystemInput<'a, 'f, E>
where
    E: e::Environment,
{
    /// The root directory of the project being built.
    pub root: &'a Path,
    /// The user's directories, which `qc://<what>` paths resolve against.
    pub dirs: Option<&'a Dirs>,
    /// Set of facts.
    pub facts: &'a Facts,
    /// Data loaded from hierarchy.
    pub data: &'a Data,
    /// Source of environment variables.
    pub environment: E,
    /// Detected primary package manager for the system.
    pub packages: &'a packages::Provider,
    /// Unit allocator to use.
    pub allocator: &'a UnitAllocator,
    /// File utilities.
    pub file_system: &'a FileSystem<'f>,
    /// State accessor.
    pub state: &'a State<'a>,
    /// Current time.
    pub now: Timestamp,
    /// Current optsion.
    pub opts: &'a Opts,
    /// Where warnings are reported.
    pub scope: &'a Scope,
    /// Paths the system manages which are already up to date.
    pub unchanged: &'a Mutex<Vec<Unchanged>>,
}

/// A managed path which is already up to date, and what it is written from.
///
/// A directory is only kept, never recorded as written.
#[derive(Debug)]
pub struct Unchanged {
    pub path: PathBuf,
    pub kind: FileKind,
    pub from: Option<PathBuf>,
}

impl<E> SystemInput<'_, '_, E>
where
    E: e::Environment,
{
    /// Record a managed path which needs no change.
    pub fn record_unchanged(
        &self,
        path: &Path,
        kind: FileKind,
        from: Option<&Path>,
    ) -> Result<(), Error> {
        self.unchanged
            .lock()
            .map_err(|_| Message::LockPoisoned)?
            .push(Unchanged {
                path: path.to_owned(),
                kind,
                from: from.map(Path::to_owned),
            });
        Ok(())
    }
}

/// Helper structure used to resolve dependencies.
#[derive(Default)]
pub enum Dependency<'a> {
    /// Transitive dependency, where we have to look up other systems to fully resolve.
    Transitive(&'a [String]),
    /// Direct dependency to another unit.
    Direct(UnitId),
    /// No dependencies.
    #[default]
    None,
}

impl<'a> Dependency<'a> {
    /// Resolve all unit dependencies for the current dependency.
    pub fn resolve(
        &self,
        systems: &HashMap<&'a str, Dependency<'a>>,
    ) -> impl IntoIterator<Item = crate::unit::Dependency> {
        let mut ids = Vec::new();
        let mut seen = HashSet::new();

        let mut queue = VecDeque::new();
        queue.push_back(self);

        while let Some(dependency) = queue.pop_front() {
            match *dependency {
                Dependency::Transitive(requires) => {
                    for id in requires {
                        if seen.insert(id.as_str()) {
                            queue.extend(systems.get(id.as_str()));
                        }
                    }
                }
                Dependency::Direct(id) => ids.push(crate::unit::Dependency::Unit(id)),
                Dependency::None => continue,
            }
        }

        ids
    }
}

#[cfg(test)]
mod tests {
    use super::{Dependency, System, translate};
    use crate::unit::{self, Unit, UnitAllocator};
    use serde::Deserialize;
    use std::collections::HashMap;

    #[derive(Deserialize)]
    struct Systems {
        systems: Vec<System>,
    }

    #[test]
    fn translated_in_configuration_order() {
        let config = r#"
[[systems]]
type = "path"
id = "a"
paths = []

[[systems]]
type = "only-for"

[[systems.systems]]
type = "only-for"

[[systems.systems.systems]]
type = "path"
id = "b"
paths = []

[[systems.systems]]
type = "path"
id = "c"
paths = []

[[systems]]
type = "path"
id = "d"
paths = []
"#;

        let config = toml::from_str::<Systems>(config).unwrap();
        let ids = translate(&config.systems)
            .into_iter()
            .map(System::id)
            .collect::<Vec<_>>();

        assert_eq!(ids, [Some("a"), Some("b"), Some("c"), Some("d")]);
    }

    #[test]
    fn ids_are_resolved_once() {
        let id = UnitAllocator::default().unit(Unit::System).id;
        let (a, b) = (["b".to_owned(), "c".to_owned()], ["a".to_owned()]);

        let systems = HashMap::from([
            ("a", Dependency::Transitive(&a)),
            ("b", Dependency::Transitive(&b)),
            ("c", Dependency::Direct(id)),
        ]);

        let resolved = Dependency::Transitive(&b).resolve(&systems);
        let resolved = resolved.into_iter().collect::<Vec<_>>();
        assert_eq!(resolved, [unit::Dependency::Unit(id)]);
    }
}
