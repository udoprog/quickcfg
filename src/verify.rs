//! Comparing what is recorded as written with what is on disk, without changing
//! anything.

use crate::environment as e;
use crate::error::{Error, Message};
use crate::facts::Facts;
use crate::plan::{self, Output, Plan, PlanInput};
use crate::state::{FileKind, FileRecord, State};
use crate::system::{self, System};
use crate::unit::{self, Unit, UnitAllocator};
use crate::{Config, Db, Dirs, FileSystem, Opts, Timestamp, git, hierarchy, packages};
use because::Context as _;
use fanfare::{Scope, Text};
use relative_path::RelativePathBuf;
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use terrarium::{Filesystem, Kind};

/// What [run] works with.
pub struct Verify<'a> {
    /// The filesystem the recorded files are compared against.
    pub fs: &'a dyn Filesystem,
    /// The configuration root.
    pub root: &'a Path,
    pub dirs: Option<&'a Dirs>,
    /// The state database.
    pub db: &'a Db,
    /// Skip what the global excludes of git name when listing directories to
    /// compare with.
    pub global_excludes: bool,
    pub opts: &'a Opts,
    /// Where what differs is printed, and warnings are reported.
    pub scope: &'a Scope,
}

/// Something which is not as recorded.
#[derive(Debug, PartialEq, Eq)]
struct Problem {
    uri: String,
    /// The path recorded as written.
    path: PathBuf,
    issue: Issue,
}

#[derive(Debug, PartialEq, Eq)]
enum Issue {
    Missing,
    /// The contents of a file differ from those with the recorded checksum.
    Contents(Option<String>),
    /// A symlink points to the given target instead.
    Target(PathBuf),
    /// Something else is where the given kind of entry was written.
    Kind(FileKind),
    /// The URI now resolves to the given path, or to none.
    Moved(Option<PathBuf>),
}

impl fmt::Display for Issue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Issue::Missing => f.write_str("missing"),
            Issue::Contents(..) => f.write_str("contents changed"),
            Issue::Target(target) => {
                write!(f, "link target changed, now {}", target.display())
            }
            Issue::Kind(kind) => write!(f, "no longer a {}", kind.as_str()),
            Issue::Moved(Some(path)) => {
                write!(f, "moved, now resolves to {}", path.display())
            }
            Issue::Moved(None) => f.write_str("moved, no longer resolves to a path"),
        }
    }
}

/// What the configuration would write to a file now.
struct Expected {
    content: Vec<u8>,
    /// What it is rendered from, relative to the configuration root when in
    /// it. Unset for generated contents.
    source: Option<String>,
}

/// Print a line for each recorded path which differs, with a diff from a
/// changed text file to what would be written to it now.
///
/// Fails if anything differs.
pub fn run(verify: Verify<'_>) -> Result<(), Error> {
    let state = verify.db.load()?;
    let problems = inspect(verify.fs, &state.files, verify.dirs)?;

    if problems.is_empty() {
        return Ok(());
    }

    // Only a changed file needs the configuration, to tell what it should be.
    let expected = if problems
        .iter()
        .any(|p| matches!(p.issue, Issue::Contents(..)))
    {
        expected(&verify, state)
    } else {
        Ok(HashMap::new())
    };

    // The problems are listed even if there is nothing to compare them with.
    let none = HashMap::new();
    let contents = expected.as_ref().unwrap_or(&none);
    let mut list = Output::default();

    let listed = problems
        .iter()
        .try_for_each(|problem| push_problem(verify.fs, &mut list, problem, contents));

    // What was listed before a failure is still shown.
    list.print(verify.scope);
    listed?;

    expected?;
    Err(Message::Differs(problems.len()).into())
}

fn inspect(
    fs: &dyn Filesystem,
    files: &BTreeMap<String, FileRecord>,
    dirs: Option<&Dirs>,
) -> Result<Vec<Problem>, Error> {
    // A path can be recorded under more than one URI, of which only the latest
    // says what was written there.
    let mut latest = HashMap::<&str, &FileRecord>::new();

    for file in files.values() {
        let entry = latest.entry(&file.path).or_insert(file);

        if file.updated > entry.updated {
            *entry = file;
        }
    }

    let mut problems = Vec::new();

    for (uri, file) in files {
        let path = Path::new(&file.path);

        let mut problem = |issue| {
            problems.push(Problem {
                uri: uri.clone(),
                path: path.to_owned(),
                issue,
            })
        };

        if let Some(dirs) = dirs
            && uri.starts_with("qc://")
        {
            let now = dirs.resolve(uri);

            if now.as_deref() != Some(path) {
                problem(Issue::Moved(now));
            }
        }

        if latest
            .get(file.path.as_str())
            .is_some_and(|l| std::ptr::eq(*l, file))
            && let Some(issue) = compare(fs, path, file)?
        {
            problem(issue);
        }
    }

    Ok(problems)
}

/// Compare what is at `path` with what was written there.
fn compare(fs: &dyn Filesystem, path: &Path, file: &FileRecord) -> Result<Option<Issue>, Error> {
    let meta = match fs.symlink_metadata(path) {
        Ok(meta) => meta,
        // Also when a directory above it has been replaced by a file.
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            return Ok(Some(Issue::Missing));
        }
        Err(e) => return Err(e).with_context(|| Message::ReadingMetadata(path.to_owned())),
    };

    let same_kind = match file.kind {
        FileKind::File => meta.kind() == Kind::File,
        FileKind::Symlink => meta.kind() == Kind::Symlink,
        FileKind::Directory => meta.kind() == Kind::Dir,
    };

    if !same_kind {
        return Ok(Some(Issue::Kind(file.kind)));
    }

    let checksum = unit::checksum(fs, file.kind, path)
        .with_context(|| Message::Checksumming(path.to_owned()))?;

    if checksum == file.checksum {
        return Ok(None);
    }

    if file.kind == FileKind::Symlink {
        let target = fs
            .read_link(path)
            .with_context(|| Message::ReadingLink(path.to_owned()))?;
        return Ok(Some(Issue::Target(target)));
    }

    Ok(Some(Issue::Contents(file.checksum.clone())))
}

/// What the configuration would write to each file, by path.
///
/// Systems which fail to plan are reported and left out.
fn expected(
    verify: &Verify<'_>,
    state: crate::DiskState,
) -> Result<HashMap<PathBuf, Expected>, Error> {
    let root = verify.root;
    let config = Config::load_from(verify.fs, root)?.unwrap_or_default();
    let now = Timestamp::now();
    let state: State<'_> = state.into_state(&config, now);

    let facts = Facts::load().context(Message::LoadingFacts)?;
    let data = hierarchy::load(&config.hierarchy, root, &facts, e::Real)
        .with_context(|| Message::LoadingHierarchy(root.to_owned()))?;

    // Only systems which write files are planned, which need no package
    // manager.
    let systems = system::translate(&config.systems);

    let packages = <packages::Provider as Default>::default();
    let allocator = UnitAllocator::default();
    let mut file_system = FileSystem::new(verify.fs, &root.join(".state"), &allocator, &data)
        .ignoring_modified_times();

    if verify.global_excludes {
        file_system = file_system.with_global_excludes();
    }

    let git_system = git::setup()?;

    let (plan, errors) = Plan::build(
        &systems,
        PlanInput {
            root,
            dirs: verify.dirs,
            facts: &facts,
            data: &data,
            environment: e::Real,
            packages: &packages,
            allocator: &allocator,
            file_system: &file_system,
            state: &state,
            now,
            opts: verify.opts,
            git_system: &*git_system,
            scope: verify.scope,
            select: |system| {
                matches!(
                    system,
                    System::CopyDir(..)
                        | System::LinkDir(..)
                        | System::Link(..)
                        | System::Paths(..)
                )
            },
        },
    )?;

    for e in errors {
        log::warn!("No diffs for system {}: {:#}", e.system, e.error);
    }

    let mut out = HashMap::new();

    for unit in plan.units() {
        let (path, content) = match unit.unit() {
            Unit::CopyFile(u) => {
                let content = verify
                    .fs
                    .read(&u.from)
                    .with_context(|| Message::Reading(u.from.clone()))?;
                (&u.to, content)
            }
            Unit::CopyTemplate(u) => {
                let (template, values) = unit::CopyTemplate::load(verify.fs, &u.from, &data)?;
                let content = unit::CopyTemplate::render(&u.from, &template, &values)?;
                (&u.to, content)
            }
            Unit::WriteTemplate(u) => (&u.to, u.content.clone()),
            Unit::WriteFile(u) => (&u.to, u.content.clone()),
            _ => continue,
        };

        let source = unit
            .unit()
            .writes()
            .and_then(|(.., from)| from)
            .map(|from| source_name(from, root));

        out.insert(path.clone(), Expected { content, source });
    }

    Ok(out)
}

/// Name a source relative to the configuration root, when it is in it.
fn source_name(from: &Path, root: &Path) -> String {
    from.strip_prefix(root)
        .ok()
        .and_then(|rest| RelativePathBuf::from_path(rest).ok())
        .map(RelativePathBuf::into_string)
        .unwrap_or_else(|| from.display().to_string())
}

fn push_problem(
    fs: &dyn Filesystem,
    list: &mut Output,
    problem: &Problem,
    contents: &HashMap<PathBuf, Expected>,
) -> Result<(), Error> {
    let Problem { uri, path, issue } = problem;

    list.push(
        Text::new()
            .emphasis(uri)
            .plain(" ")
            .path(path.display().to_string())
            .plain(": ")
            .removed(issue.to_string()),
    );

    let Issue::Contents(recorded) = issue else {
        return Ok(());
    };

    let Some(new) = contents.get(path) else {
        return Ok(());
    };

    let old = fs
        .read(path)
        .with_context(|| Message::Reading(path.clone()))?;

    // The source may have become what is on disk since the problem was found.
    if old == new.content {
        return Ok(());
    }

    let now = match &new.source {
        Some(source) => format!("what {source} renders now"),
        None => String::from("what qc generates now"),
    };

    list.push(
        Text::new()
            .plain("  ")
            .muted(format!("(- on disk, + {now})")),
    );

    // Only the checksum of what was written is kept.
    if recorded.as_deref() != Some(unit::sha256(&new.content).as_str()) {
        list.push(Text::new().plain("  ").muted(
            "qc does not know what it wrote: the recorded checksum does not match + either",
        ));
    }

    plan::file_diff(list, path, &old, &new.content);
    Ok(())
}

#[cfg(test)]
mod tests;
