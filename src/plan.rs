//! The execution plan: every unit the systems want to run, wired into a
//! dependency graph and ordered into stages before anything runs.
//!
//! A [Plan] is executed as-is by a normal run, and can be described as a
//! [Report] for `--plan`.

use crate::{
    Data, Dirs, Facts, FileSystem, Opts, Timestamp, UnitAllocator, environment as e,
    error::{Error, Message},
    file_system, git,
    hierarchy::HashTable,
    os, packages,
    stage::{self, Schedule},
    state::{FileKind, FileRecord, State},
    system::{self, System, SystemInput, Systems, Translated, Unchanged},
    unit::{self, Dependency, SystemUnit, Unit, UnitId},
};
use because::Context as _;
use fanfare::Scope;
use relative_path::RelativePathBuf;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use terrarium::Filesystem;

mod check;
mod execute;
mod overlap;
mod remove;
mod render;
mod requires;

pub use self::check::{Check, Conflict, Reason};
pub use self::execute::Execute;
pub use self::render::Output;
pub(crate) use self::render::file_diff;

/// Files larger than this are not read for checksums or content diffs.
const MAX_CONTENT: u64 = 1 << 20;

/// Inputs needed to plan all systems.
#[derive(Clone, Copy)]
pub struct PlanInput<'a, 'f, E>
where
    E: e::Environment,
{
    pub root: &'a Path,
    pub dirs: Option<&'a Dirs>,
    pub facts: &'a Facts,
    pub data: &'a Data,
    pub environment: E,
    pub packages: &'a packages::Provider,
    pub allocator: &'a UnitAllocator,
    pub file_system: &'a FileSystem<'f>,
    pub state: &'a State<'a>,
    pub now: Timestamp,
    pub opts: &'a Opts,
    pub git_system: &'a dyn git::GitSystem,
    /// Where warnings are reported.
    pub scope: &'a Scope,
    /// Which systems to plan. The others keep their number.
    pub select: fn(&System) -> bool,
}

/// A system as planned.
pub struct PlannedSystem {
    pub id: Option<String>,
    pub description: String,
    pub requires: Vec<String>,
    /// Managed paths which are already up to date.
    pub unchanged: Vec<PathBuf>,
    /// What to record for the unchanged paths and existing directories.
    records: Vec<Listed>,
    /// Managed directories which already exist.
    directories: Vec<PathBuf>,
}

/// An unchanged path or existing directory a system manages.
struct Listed {
    uri: String,
    /// What to record for it. Its checksum is filled in then.
    file: FileRecord,
    /// What it is copied from, if only their modification times were compared.
    by_time: Option<PathBuf>,
}

/// A system which failed to plan.
pub struct SystemError {
    pub system: String,
    pub error: Error,
}

/// The full execution plan.
pub struct Plan {
    pub systems: Vec<PlannedSystem>,
    pub schedule: Schedule,
    /// Recorded files to forget, by URI and recorded path.
    forget: Vec<(String, String)>,
}

impl Plan {
    /// Plan all the given systems, in parallel on the current rayon pool.
    ///
    /// Systems which fail to plan are returned beside the plan of the rest.
    pub fn build<E>(
        systems: Systems,
        input: PlanInput<'_, '_, E>,
    ) -> Result<(Plan, Vec<SystemError>), Error>
    where
        E: Copy + Send + Sync + e::Environment,
    {
        use rayon::prelude::*;

        let Systems {
            systems,
            groups,
            mut errors,
        } = systems;

        if let Err(error) = requires::check(&systems, &groups) {
            report_errors(input.scope, &errors);
            return Err(error);
        }

        let allocator = input.allocator;

        let results = systems
            .par_iter()
            .map(|Translated { system, .. }| {
                if !(input.select)(system) {
                    return Ok((Vec::new(), Vec::new()));
                }

                let unchanged = Mutex::new(Vec::new());

                let units = system.apply(SystemInput {
                    root: input.root,
                    dirs: input.dirs,
                    facts: input.facts,
                    data: input.data,
                    packages: input.packages,
                    environment: input.environment,
                    allocator,
                    file_system: input.file_system,
                    state: input.state,
                    now: input.now,
                    opts: input.opts,
                    scope: input.scope,
                    unchanged: &unchanged,
                })?;

                let unchanged = unchanged.into_inner().map_err(|_| Message::LockPoisoned)?;

                Ok::<_, Error>((units, unchanged))
            })
            .collect::<Vec<_>>();

        let mut planned = Vec::with_capacity(systems.len());
        let mut post_systems = HashMap::<&str, Vec<system::Dependency>>::new();
        let mut pre_systems = Vec::new();
        let mut all_units = Vec::new();
        let mut claims = Vec::new();

        for (index, (translated, result)) in systems.iter().zip(results).enumerate() {
            let Translated {
                system, requires, ..
            } = translated;

            let mut entry = PlannedSystem {
                id: system.id().map(str::to_owned),
                description: system.to_string(),
                requires: requires.clone(),
                unchanged: Vec::new(),
                records: Vec::new(),
                directories: Vec::new(),
            };

            let (mut units, unchanged) = match result {
                Ok(result) => result,
                Err(error) => {
                    errors.push(SystemError {
                        system: system.to_string(),
                        error,
                    });
                    planned.push(entry);
                    continue;
                }
            };

            for Unchanged {
                path,
                kind,
                from,
                by_time,
            } in unchanged
            {
                claims.push(overlap::Claim {
                    path: path.clone(),
                    system: index,
                    kind: match kind {
                        FileKind::Directory => overlap::Kind::Dir,
                        FileKind::File | FileKind::Symlink => overlap::Kind::Leaf,
                    },
                    from: from.clone(),
                });

                let recorded = record(&path, kind, from.as_deref(), &input, index, system);

                entry.records.extend(recorded.map(|(uri, file)| Listed {
                    uri,
                    file,
                    by_time: from.filter(|_| by_time),
                }));

                if kind == FileKind::Directory {
                    entry.directories.push(path);
                } else {
                    entry.unchanged.push(path);
                }
            }

            planned.push(entry);

            for unit in &mut units {
                unit.system = Some(index);
                unit.record = unit
                    .unit()
                    .writes()
                    .and_then(|(path, kind, from)| record(path, kind, from, &input, index, system))
                    .map(Box::new);

                claims.extend(overlap::Claim::of_unit(unit, index));
            }

            if !requires.is_empty() {
                // Finishes before any unit in the system.
                let mut pre = allocator.unit(Unit::System);
                pre.system = Some(index);

                for unit in &mut units {
                    unit.dependencies.push(Dependency::Unit(pre.id));
                }

                pre_systems.push((pre, system::Dependency::Transitive(requires)));
            }

            if translated.names().next().is_some() {
                let dependency = if units.is_empty() {
                    // Nothing to depend on, so depend on what it requires.
                    system::Dependency::Transitive(requires)
                } else {
                    // Finishes after every unit in the system, for others to depend on.
                    let mut post = allocator.unit(Unit::System);
                    post.system = Some(index);
                    post.dependencies
                        .extend(units.iter().map(|u| Dependency::Unit(u.id)));
                    let id = post.id;
                    all_units.push(post);
                    system::Dependency::Direct(id)
                };

                for name in translated.names() {
                    post_systems.entry(name).or_default().push(dependency);
                }
            }

            all_units.extend(units);
        }

        // What requires a group without any systems waits for what it requires.
        for group in &groups {
            for name in group.names() {
                post_systems
                    .entry(name)
                    .or_default()
                    .push(system::Dependency::Transitive(&group.requires));
            }
        }

        let overlaps = overlap::find(&claims);

        if !overlaps.is_empty() {
            report_errors(input.scope, &errors);
            overlap::render(&overlaps, &systems, input.root).print(input.scope);
            return Err(Message::SharedPaths(overlaps.len()).into());
        }

        for (mut pre, depend) in pre_systems {
            pre.dependencies.extend(depend.resolve(&post_systems));
            all_units.push(pre);
        }

        // What a failed system would have written is unknown.
        let removals = if errors.is_empty() {
            let produced = all_units
                .iter()
                .filter_map(|u| u.unit().path())
                .chain(
                    planned
                        .iter()
                        .flat_map(|s| s.unchanged.iter().chain(&s.directories))
                        .map(PathBuf::as_path),
                )
                .map(Path::to_owned)
                .collect::<HashSet<_>>();

            let leaves = all_units
                .iter()
                .filter_map(|u| u.unit().writes())
                .filter(|(_, kind, _)| *kind != FileKind::Directory)
                .map(|(path, ..)| path)
                .chain(
                    planned
                        .iter()
                        .flat_map(|s| &s.unchanged)
                        .map(PathBuf::as_path),
                )
                .collect::<Vec<_>>();

            remove::plan(
                input.file_system.fs(),
                input.root,
                &input.state.files,
                &produced,
                &leaves,
                |path| uri(path, input.dirs),
                allocator,
            )?
        } else {
            remove::Removals::default()
        };

        all_units.extend(removals.units);

        let plan = Plan {
            systems: planned,
            schedule: stage::schedule(all_units),
            forget: removals.forget,
        };

        Ok((plan, errors))
    }

    pub(crate) fn units(&self) -> impl Iterator<Item = &SystemUnit> {
        self.schedule
            .stages
            .iter()
            .flat_map(|s| s.units.iter())
            .chain(self.schedule.unscheduled.iter())
    }

    /// Describe what the plan would do, inspecting the filesystem without
    /// changing it.
    pub fn report(&self, fs: &Filesystem, data: &Data, state: &State<'_>) -> Result<Report, Error> {
        let mut providers = HashMap::<Dependency, BTreeSet<UnitId>>::new();

        for unit in self.units() {
            providers
                .entry(Dependency::Unit(unit.id))
                .or_default()
                .insert(unit.id);

            for p in &unit.provides {
                providers.entry(*p).or_default().insert(unit.id);
            }
        }

        let describe = |unit: &SystemUnit| -> Result<UnitReport, Error> {
            let mut depends_on = BTreeSet::new();
            let mut missing = Vec::new();

            for d in &unit.dependencies {
                match providers.get(d) {
                    Some(ids) => depends_on.extend(ids.iter().copied()),
                    None => missing.push(dependency_name(d)),
                }
            }

            Ok(UnitReport {
                id: unit.id,
                system: unit.system,
                kind: unit.unit().kind(),
                description: unit.unit().to_string(),
                thread_local: unit.thread_local,
                depends_on: depends_on.into_iter().collect(),
                missing,
                change: describe_change(fs, unit.unit(), data, state)?,
            })
        };

        let mut stages = Vec::with_capacity(self.schedule.stages.len());

        for s in &self.schedule.stages {
            stages.push(StageReport {
                thread_local: s.thread_local,
                units: s.units.iter().map(describe).collect::<Result<_, _>>()?,
            });
        }

        let unscheduled = self
            .schedule
            .unscheduled
            .iter()
            .map(describe)
            .collect::<Result<Vec<_>, _>>()?;

        let systems = self
            .systems
            .iter()
            .map(|s| SystemReport {
                id: s.id.clone(),
                description: s.description.clone(),
                requires: s.requires.clone(),
                unchanged: s.unchanged.clone(),
            })
            .collect::<Vec<_>>();

        let mut summary = BTreeMap::new();

        for unit in stages.iter().flat_map(|s| &s.units).chain(&unscheduled) {
            if let Some(change) = &unit.change {
                let count = summary.entry(change.action).or_insert(0usize);
                *count = count.saturating_add(1);
            }
        }

        let unchanged = systems
            .iter()
            .fold(0usize, |n, s| n.saturating_add(s.unchanged.len()));

        if unchanged > 0 {
            summary.insert(Action::Unchanged, unchanged);
        }

        let conflicts = self.check(fs, data, state)?.conflicts;

        Ok(Report {
            systems,
            stages,
            unscheduled,
            summary,
            conflicts,
        })
    }
}

/// Report the systems which failed to plan when there is no plan to return them
/// beside, so that one run shows everything that is wrong.
fn report_errors(scope: &Scope, errors: &[SystemError]) {
    for e in errors {
        scope.step(&e.system).fail_with(&e.error);
    }
}

/// What to record for a path a system writes, unless it is not UTF-8.
fn record<E>(
    path: &Path,
    kind: FileKind,
    from: Option<&Path>,
    input: &PlanInput<'_, '_, E>,
    index: usize,
    system: &System,
) -> Option<(String, FileRecord)>
where
    E: e::Environment,
{
    let (Some(uri), Some(text)) = (uri(path, input.dirs), path.to_str()) else {
        input.scope.warning(format_args!(
            "not recording a path which is not UTF-8: {}",
            path.display()
        ));
        return None;
    };

    let source = from.and_then(|from| match from.strip_prefix(input.root) {
        Ok(rest) => RelativePathBuf::from_path(rest)
            .ok()
            .map(RelativePathBuf::into_string),
        Err(..) => from.to_str().map(str::to_owned),
    });

    let file = FileRecord {
        path: text.to_owned(),
        kind,
        checksum: None,
        system_index: index,
        system_id: system.id().map(str::to_owned),
        system_type: system.kind().to_owned(),
        source,
        updated: input.now,
    };

    Some((uri, file))
}

/// The URI a path is recorded under.
fn uri(path: &Path, dirs: Option<&Dirs>) -> Option<String> {
    match dirs {
        Some(dirs) => dirs.uri(path),
        None => path.to_str().map(str::to_owned),
    }
}

fn dependency_name(d: &Dependency) -> String {
    match d {
        Dependency::File(id) => format!("file #{id}"),
        Dependency::Dir(id) => format!("directory #{id}"),
        Dependency::Unit(id) => format!("unit #{id}"),
    }
}

/// What happens to a path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Action {
    /// The path does not exist and is created.
    Create,
    /// The contents of an existing file change.
    Update,
    /// The contents are unchanged; timestamps and permissions are re-synced.
    Touch,
    /// Only the permissions change.
    Permissions,
    /// A symlink is created.
    Link,
    /// An existing symlink is pointed elsewhere.
    Relink,
    /// A path which is no longer written is removed.
    Remove,
    /// Nothing changes.
    Unchanged,
}

impl Action {
    pub fn as_str(self) -> &'static str {
        match self {
            Action::Create => "create",
            Action::Update => "update",
            Action::Touch => "touch",
            Action::Permissions => "permissions",
            Action::Link => "link",
            Action::Relink => "relink",
            Action::Remove => "remove",
            Action::Unchanged => "unchanged",
        }
    }
}

impl fmt::Display for Action {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    File,
    Dir,
    Symlink,
    Other,
}

/// Metadata of a path, before or after.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Meta {
    pub kind: Kind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    /// Permission bits, where the platform has them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link: Option<PathBuf>,
    /// FxHash64 of the contents, as hex.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checksum: Option<String>,
}

impl Meta {
    fn new(kind: Kind) -> Self {
        Meta {
            kind,
            size: None,
            mode: None,
            link: None,
            checksum: None,
        }
    }
}

/// Contents before and after, for a content diff.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum Content {
    Text { old: Option<String>, new: String },
    Binary,
}

/// The change to one path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Change {
    pub path: PathBuf,
    pub action: Action,
    pub old: Option<Meta>,
    pub new: Option<Meta>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<Content>,
}

#[derive(Debug, Serialize)]
pub struct UnitReport {
    pub id: UnitId,
    pub system: Option<usize>,
    pub kind: &'static str,
    pub description: String,
    pub thread_local: bool,
    pub depends_on: Vec<UnitId>,
    /// Dependencies no unit provides.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub missing: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub change: Option<Change>,
}

#[derive(Debug, Serialize)]
pub struct StageReport {
    pub thread_local: bool,
    pub units: Vec<UnitReport>,
}

#[derive(Debug, Serialize)]
pub struct SystemReport {
    pub id: Option<String>,
    pub description: String,
    pub requires: Vec<String>,
    pub unchanged: Vec<PathBuf>,
}

/// A description of what a plan would do.
#[derive(Debug, Serialize)]
pub struct Report {
    pub systems: Vec<SystemReport>,
    pub stages: Vec<StageReport>,
    /// Units which can never run, since a dependency is never provided.
    pub unscheduled: Vec<UnitReport>,
    /// Number of paths per action.
    pub summary: BTreeMap<Action, usize>,
    /// Paths which stop a run unless it is forced.
    pub conflicts: Vec<Conflict>,
}

impl Report {
    fn units(&self) -> impl Iterator<Item = &UnitReport> {
        self.stages
            .iter()
            .flat_map(|s| s.units.iter())
            .chain(self.unscheduled.iter())
    }
}

/// Describe what the given unit does to the filesystem, if anything.
fn describe_change(
    fs: &Filesystem,
    unit: &Unit,
    data: &Data,
    state: &State<'_>,
) -> Result<Option<Change>, Error> {
    let change = match unit {
        Unit::CopyFile(u) => {
            let (new, new_bytes) = inspect_source(fs, &u.from)?;
            let (old, old_bytes) = inspect(fs, &u.to)?;
            let action = content_action(old.as_ref(), &new);
            let content = content(old_bytes.as_deref(), new_bytes.as_deref());
            file_change(&u.to, action, old, new, content)
        }
        Unit::CopyTemplate(u) => {
            let (source, _) = inspect_source(fs, &u.from)?;
            let (old, old_bytes) = inspect(fs, &u.to)?;
            let (template, values) = unit::CopyTemplate::load(fs, &u.from, data)?;

            if u.to_exists && state.is_hash_fresh(&u.id(), (HashTable(&values), &template)) {
                let mut new = old.clone().unwrap_or_else(|| Meta::new(Kind::File));
                new.mode = source.mode;
                return Ok(Some(file_change(&u.to, Action::Touch, old, new, None)));
            }

            let rendered = unit::CopyTemplate::render(&u.from, &template, &values)?;

            let new = Meta {
                kind: Kind::File,
                size: u64::try_from(rendered.len()).ok(),
                mode: source.mode,
                link: None,
                checksum: Some(checksum(&rendered)),
            };

            let action = content_action(old.as_ref(), &new);
            let content = content(old_bytes.as_deref(), Some(&rendered));
            file_change(&u.to, action, old, new, content)
        }
        Unit::WriteTemplate(u) => {
            let (source, _) = inspect_source(fs, &u.from)?;
            let (old, old_bytes) = inspect(fs, &u.to)?;

            let new = Meta {
                kind: Kind::File,
                size: u64::try_from(u.content.len()).ok(),
                mode: source.mode,
                link: None,
                checksum: Some(checksum(&u.content)),
            };

            let action = content_action(old.as_ref(), &new);
            let content = content(old_bytes.as_deref(), Some(&u.content));
            file_change(&u.to, action, old, new, content)
        }
        Unit::WriteFile(u) => {
            let (old, old_bytes) = inspect(fs, &u.to)?;

            let new = Meta {
                kind: Kind::File,
                size: u64::try_from(u.content.len()).ok(),
                mode: old.as_ref().and_then(|m| m.mode),
                link: None,
                checksum: Some(checksum(&u.content)),
            };

            let action = content_action(old.as_ref(), &new);
            let content = content(old_bytes.as_deref(), Some(&u.content));
            file_change(&u.to, action, old, new, content)
        }
        Unit::CopyPermissions(u) => {
            let (source, _) = inspect_source(fs, &u.from)?;
            let (old, _) = inspect(fs, &u.to)?;
            let mut new = old.clone().unwrap_or_else(|| Meta::new(Kind::File));
            new.mode = source.mode;
            file_change(&u.to, Action::Permissions, old, new, None)
        }
        Unit::Symlink(u) => {
            let (old, _) = inspect(fs, &u.path)?;
            let mut new = Meta::new(Kind::Symlink);
            new.link = Some(u.link.clone());
            let action = if u.remove {
                Action::Relink
            } else {
                Action::Link
            };
            file_change(&u.path, action, old, new, None)
        }
        Unit::Remove(u) => {
            let path = u.path();
            let (old, old_bytes) = inspect(fs, path)?;
            let content = old_bytes.and_then(|old| content(Some(&old), Some(&[])));

            Change {
                path: path.to_owned(),
                action: Action::Remove,
                old,
                new: None,
                content,
            }
        }
        Unit::CreateDir(unit::CreateDir(path)) => Change {
            path: path.clone(),
            action: Action::Create,
            old: None,
            new: Some(Meta::new(Kind::Dir)),
            content: None,
        },
        Unit::Download(u) => {
            let (old, _) = inspect(fs, &u.path)?;

            let action = match &old {
                Some(m) if m.kind == Kind::File => Action::Unchanged,
                _ => Action::Create,
            };

            file_change(&u.path, action, old, Meta::new(Kind::File), None)
        }
        Unit::AddMode(u) => {
            let (old, _) = inspect(fs, &u.path)?;
            let mut new = old.clone().unwrap_or_else(|| Meta::new(Kind::File));

            if let Some(mode) = new.mode {
                new.mode = Some(mode | u.unix_mode());
            }

            file_change(&u.path, Action::Permissions, old, new, None)
        }
        _ => return Ok(None),
    };

    Ok(Some(change))
}

fn file_change(
    path: &Path,
    action: Action,
    old: Option<Meta>,
    new: Meta,
    content: Option<Content>,
) -> Change {
    Change {
        path: path.to_owned(),
        action,
        old,
        new: Some(new),
        content,
    }
}

fn content_action(old: Option<&Meta>, new: &Meta) -> Action {
    match old {
        None => Action::Create,
        Some(old) if old.checksum.is_some() && old.checksum == new.checksum => Action::Touch,
        Some(_) => Action::Update,
    }
}

fn content(old: Option<&[u8]>, new: Option<&[u8]>) -> Option<Content> {
    let new = new?;

    let text = |bytes: &[u8]| {
        if bytes.contains(&0) {
            return None;
        }

        std::str::from_utf8(bytes).ok().map(str::to_owned)
    };

    let Some(new) = text(new) else {
        return Some(Content::Binary);
    };

    let old = match old {
        Some(old) => match text(old) {
            Some(old) => Some(old),
            None => return Some(Content::Binary),
        },
        None => None,
    };

    Some(Content::Text { old, new })
}

fn checksum(bytes: &[u8]) -> String {
    use std::hash::Hasher;

    let mut hasher = fxhash::FxHasher64::default();
    hasher.write(bytes);
    format!("{:016x}", hasher.finish())
}

/// Inspect a path without following symlinks, reading the contents of small
/// regular files.
fn inspect(fs: &Filesystem, path: &Path) -> Result<(Option<Meta>, Option<Vec<u8>>), Error> {
    let Some(m) = file_system::try_open_meta(fs, path)? else {
        return Ok((None, None));
    };

    let kind = match m.kind() {
        terrarium::Kind::Symlink => Kind::Symlink,
        terrarium::Kind::Dir => Kind::Dir,
        terrarium::Kind::File => Kind::File,
        _ => Kind::Other,
    };

    let mut meta = Meta::new(kind);
    meta.mode = os::mode(&m);

    let mut bytes = None;

    match kind {
        Kind::Symlink => {
            meta.link = Some(
                fs.read_link(path)
                    .with_context(|| Message::ReadingLink(path.to_owned()))?,
            );
            meta.mode = None;
        }
        Kind::File => {
            meta.size = Some(m.len());

            if m.len() <= MAX_CONTENT {
                let content = fs
                    .read(path)
                    .with_context(|| Message::Reading(path.to_owned()))?;
                meta.checksum = Some(checksum(&content));
                bytes = Some(content);
            }
        }
        _ => {}
    }

    Ok((Some(meta), bytes))
}

fn inspect_source(fs: &Filesystem, path: &Path) -> Result<(Meta, Option<Vec<u8>>), Error> {
    match inspect(fs, path)? {
        (Some(meta), bytes) => Ok((meta, bytes)),
        (None, _) => Err(Message::MissingSource(path.to_owned()).into()),
    }
}

#[cfg(test)]
mod tests;
