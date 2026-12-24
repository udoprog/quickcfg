//! Things to do.

use crate::{
    Data, Dirs, Facts, FileSystem, Opts, SystemUnit, Timestamp, UnitAllocator, UnitId,
    environment as e,
    error::{Error, Message},
    packages,
    plan::SystemError,
    state::{FileKind, State},
    unit::Unit,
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
    /// Expand and discard the current system into those it reads from the
    /// hierarchy.
    Read(&'a FromDb),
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

#[derive(Deserialize, Debug, Clone, PartialEq, Eq)]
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

/// A system, and where it was expanded from.
pub struct Translated {
    pub system: System,
    /// What the system requires, and every `from-db` system it was read by.
    pub requires: Vec<String>,
    /// The ids of every `from-db` system it was read by. What requires one of
    /// them waits for this system.
    pub within: Vec<String>,
}

impl Translated {
    /// The ids by which other systems can wait for this one.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.system
            .id()
            .into_iter()
            .chain(self.within.iter().map(String::as_str))
    }
}

/// The systems to plan, with those which stand for others expanded.
#[derive(Default)]
pub struct Systems {
    /// The systems to apply in configuration order, with those which stand for
    /// others expanded in their place.
    pub systems: Vec<Translated>,
    /// The `from-db` systems which were expanded.
    pub groups: Vec<Translated>,
    /// The `from-db` systems which could not be read.
    pub errors: Vec<SystemError>,
}

/// Expand the systems which stand for others, reading those in `data`.
pub fn translate(systems: &[System], data: &Data, scope: &Scope) -> Systems {
    let mut out = Systems::default();
    expand(systems, &Parents::default(), data, scope, &mut out);
    out
}

/// The `from-db` systems which others are read by.
#[derive(Default, Clone)]
struct Parents<'a> {
    requires: Vec<String>,
    ids: Vec<String>,
    /// What each of them reads.
    read: Vec<&'a FromDb>,
}

impl Parents<'_> {
    fn translated(&self, system: &System) -> Translated {
        let mut requires = system.requires().to_vec();

        for id in &self.requires {
            if !requires.contains(id) {
                requires.push(id.clone());
            }
        }

        Translated {
            system: system.clone(),
            requires,
            within: self.ids.clone(),
        }
    }
}

fn expand(
    systems: &[System],
    parents: &Parents<'_>,
    data: &Data,
    scope: &Scope,
    out: &mut Systems,
) {
    for system in systems {
        match system.translate() {
            Translation::Discard => {}
            Translation::Keep => out.systems.push(parents.translated(system)),
            Translation::Expand(systems) => expand(systems, parents, data, scope, out),
            Translation::Read(from_db) => {
                let result = if parents.read.iter().any(|p| p.reads_same(from_db)) {
                    Err(Message::ReadsItself(from_db.key.clone()).into())
                } else {
                    from_db.read(scope, data)
                };

                let group = parents.translated(system);

                match result {
                    Ok(systems) => {
                        let mut parents = parents.clone();
                        parents.requires.clone_from(&group.requires);
                        parents.ids.extend(from_db.id.clone());
                        parents.read.push(from_db);
                        expand(&systems, &parents, data, scope, out);
                    }
                    Err(error) => out.errors.push(SystemError {
                        system: system.to_string(),
                        error,
                    }),
                }

                out.groups.push(group);
            }
        }
    }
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
    /// Whether it was only found to have the modification time of `from`,
    /// without comparing the contents.
    pub by_time: bool,
    /// Whether a unit still changes its permissions, but not its contents.
    pub permissions: bool,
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
        self.push_unchanged(Unchanged {
            path: path.to_owned(),
            kind,
            from: from.map(Path::to_owned),
            by_time: false,
            permissions: false,
        })
    }

    /// Record a file which is copied or rendered from another, unless `unit`
    /// writes its contents.
    ///
    /// With `by_time` it is taken as up to date for having the modification
    /// time of `from`.
    pub fn record_file(
        &self,
        path: &Path,
        from: &Path,
        by_time: bool,
        unit: Option<&SystemUnit>,
    ) -> Result<(), Error> {
        let permissions = match unit.map(SystemUnit::unit) {
            None => false,
            Some(Unit::CopyPermissions(..)) => true,
            Some(..) => return Ok(()),
        };

        self.push_unchanged(Unchanged {
            path: path.to_owned(),
            kind: FileKind::File,
            from: Some(from.to_owned()),
            by_time,
            permissions,
        })
    }

    fn push_unchanged(&self, unchanged: Unchanged) -> Result<(), Error> {
        self.unchanged
            .lock()
            .map_err(|_| Message::LockPoisoned)?
            .push(unchanged);
        Ok(())
    }
}

/// Helper structure used to resolve dependencies.
#[derive(Default, Clone, Copy)]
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
        systems: &HashMap<&'a str, Vec<Dependency<'a>>>,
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
                            queue.extend(systems.get(id.as_str()).into_iter().flatten());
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
    use super::{Dependency, System, Systems, translate};
    use crate::hierarchy::Data;
    use crate::unit::{self, Unit, UnitAllocator};
    use fanfare::testing::Recorder;
    use serde::Deserialize;
    use std::collections::HashMap;

    #[derive(Deserialize)]
    struct Config {
        systems: Vec<System>,
    }

    fn translated(systems: &str, data: &str) -> Systems {
        let config = toml::from_str::<Config>(systems).unwrap();
        let data = Data::new(None, [toml::from_str(data).unwrap()]);
        translate(&config.systems, &data, &Recorder::new())
    }

    fn ids(systems: &Systems) -> Vec<Option<&str>> {
        systems.systems.iter().map(|s| s.system.id()).collect()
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

        let systems = translated(config, "");
        assert_eq!(ids(&systems), [Some("a"), Some("b"), Some("c"), Some("d")]);
    }

    #[test]
    fn ids_are_resolved_once() {
        let id = UnitAllocator::default().unit(Unit::System).id;
        let (a, b) = (["b".to_owned(), "c".to_owned()], ["a".to_owned()]);

        let systems = HashMap::from([
            ("a", vec![Dependency::Transitive(&a)]),
            ("b", vec![Dependency::Transitive(&b)]),
            ("c", vec![Dependency::Direct(id)]),
        ]);

        let resolved = Dependency::Transitive(&b).resolve(&systems);
        let resolved = resolved.into_iter().collect::<Vec<_>>();
        assert_eq!(resolved, [unit::Dependency::Unit(id)]);
    }

    #[test]
    fn entries_take_the_place_of_from_db() {
        let config = r#"
[[systems]]
type = "path"
id = "a"
paths = []

[[systems]]
type = "from-db"
id = "db"
requires = ["a"]
system = "only-for"
key = "groups"

[[systems]]
type = "path"
id = "d"
paths = []
"#;

        let data = r#"
[[groups]]

[[groups.systems]]
type = "only-for"

[[groups.systems.systems]]
type = "path"
id = "b"
requires = ["c"]
paths = []

[[groups.systems]]
type = "from-db"
id = "nested"
system = "path"
key = "paths"

[[paths]]
id = "c"
paths = []
"#;

        let systems = translated(config, data);
        assert!(systems.errors.is_empty());
        assert_eq!(ids(&systems), [Some("a"), Some("b"), Some("c"), Some("d")]);

        let [_, b, c, d] = &systems.systems[..] else {
            panic!("expected four systems");
        };

        assert_eq!(b.requires, ["c", "a"]);
        assert_eq!(b.within, ["db"]);
        assert_eq!(c.requires, ["a"]);
        assert_eq!(c.within, ["db", "nested"]);
        assert!(d.requires.is_empty() && d.within.is_empty());
    }

    #[test]
    fn from_db_reading_itself_is_an_error() {
        let config = r#"
[[systems]]
type = "from-db"
system = "from-db"
key = "lists"
"#;

        let data = r#"
[[lists]]
system = "path"
key = "paths"

[[lists]]
system = "from-db"
key = "lists"

[[paths]]
id = "a"
paths = []
"#;

        let systems = translated(config, data);
        assert_eq!(ids(&systems), [Some("a")]);

        let [error] = &systems.errors[..] else {
            panic!("expected one error");
        };

        let error = error.error.to_string();
        assert!(error.contains("`lists`"), "{error}");
    }
}
