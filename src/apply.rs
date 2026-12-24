//! Updating the configuration repository, then applying the configuration.

use crate::error::{Error, Message};
use crate::facts::Facts;
use crate::git::{Git, GitSystem};
use crate::hierarchy::{self, Data};
use crate::http::Http;
use crate::opts::PlanFormat;
use crate::plan::{Execute, Plan, PlanInput};
use crate::unit::UnitAllocator;
use crate::{
    Config, Db, Dirs, DiskState, FileSystem, Opts, State, Timestamp, environment as e, packages,
    system,
};
use because::Context as _;
use fanfare::Scope;
use std::fmt;
use std::path::Path;
use std::time::Duration;
use terrarium::Filesystem;

/// What [run] works with.
#[derive(Clone, Copy)]
pub struct Apply<'a> {
    /// The filesystem the configuration is read from and applied to.
    pub fs: &'a Filesystem,
    /// The configuration root.
    pub root: &'a Path,
    pub dirs: Option<&'a Dirs>,
    /// The state database.
    pub db: &'a Db,
    /// Skip what the global excludes of git name when listing directories.
    pub global_excludes: bool,
    pub now: Timestamp,
    pub opts: &'a Opts,
    pub git_system: &'a dyn GitSystem,
    pub http: &'a dyn Http,
    /// Detects the package managers of the system.
    pub packages: &'a dyn Fn(&Scope, &Facts) -> Result<packages::Provider, Error>,
    pub scope: &'a Scope,
}

/// When the configuration repository was last checked for updates.
const CHECKED: &str = "git";
/// When an update was last pulled into the configuration repository.
const PULLED: &str = "git-pulled";
/// The time in [`PULLED`] of the update which was last applied.
const APPLIED: &str = "git-applied";

/// What came of updating the configuration repository.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Update {
    /// It was not checked, or that failed.
    Unchecked,
    /// There was nothing to pull.
    Current,
    /// It moved to another commit.
    Pulled,
}

/// Update the configuration repository if a check is due, then apply the
/// configuration, or print the plan.
pub fn run(apply: Apply<'_>) -> Result<(), Error> {
    let Apply {
        fs,
        root,
        db,
        now,
        opts,
        scope,
        ..
    } = apply;

    let mut stored = db.load()?;
    let mut config = Config::load_from(fs, root);

    let update = if opts.dry_run() {
        scope.note("planning only: not checking for configuration updates");
        Update::Unchecked
    } else {
        let refresh = config.as_ref().ok().map(|config| config.git_refresh);
        try_update(&apply, refresh, &stored)?
    };

    if update == Update::Pulled {
        // Stored before anything can fail, so that it is not forgotten.
        record(db, &mut stored, PULLED)?;
        config = Config::load_from(fs, root);
    }

    let pulled = not_applied(&stored);

    // With an update still to be applied, the next run checks again if this
    // one fails, since that may be fixed by then.
    if update == Update::Current && pulled.is_none() {
        record(db, &mut stored, CHECKED)?;
    }

    let config = config?;

    if opts.updates_only && !opts.dry_run() {
        if pulled.is_none() {
            return Ok(());
        }

        scope.note("configuration updated, applying it");
    }

    let mut state = stored.into_state(&config, now);
    let result = apply_config(&apply, &config, &mut state);

    if opts.dry_run() {
        return result;
    }

    if result.is_ok()
        && let Some(pulled) = pulled
    {
        state.dirty = true;
        state.last_update.insert(APPLIED.to_owned(), pulled);

        if update != Update::Unchecked {
            state.touch(CHECKED);
        }
    }

    if let Some(state) = state.serialize() {
        log::trace!("Writing state");
        db.save(&state)?;
    }

    result
}

/// Store that `name` happened now.
fn record(db: &Db, stored: &mut DiskState, name: &str) -> Result<(), Error> {
    let now = Timestamp::now();
    let mut state = DiskState::default();
    state.last_update.insert(name.to_owned(), now);
    db.save(&state)?;
    stored.last_update.insert(name.to_owned(), now);
    Ok(())
}

/// When the last update was pulled, unless it has been applied since.
fn not_applied(stored: &DiskState) -> Option<Timestamp> {
    let pulled = stored.last_update.get(PULLED)?;
    (stored.last_update.get(APPLIED) != Some(pulled)).then_some(*pulled)
}

/// Apply `config`, or print the plan.
fn apply_config(apply: &Apply<'_>, config: &Config, state: &mut State<'_>) -> Result<(), Error> {
    let &Apply {
        fs,
        root,
        dirs,
        db,
        global_excludes,
        now,
        opts,
        git_system,
        http,
        scope,
        ..
    } = apply;

    let pool = rayon::ThreadPoolBuilder::new()
        .build()
        .context(Message::ConstructingThreadPool)?;

    let facts = Facts::load().context(Message::LoadingFacts)?;
    let environment = e::Real;
    let data = hierarchy::load(&config.hierarchy, root, &facts, environment)
        .with_context(|| Message::LoadingHierarchy(root.to_owned()))?;

    let packages = (apply.packages)(scope, &facts)?;

    let allocator = UnitAllocator::default();
    let mut file_system = FileSystem::new(fs, &root.join(".state"), &allocator, &data);

    if global_excludes {
        file_system = file_system.with_global_excludes();
    }

    let systems = system::translate(&config.systems, &data, scope);

    let (plan, errors) = pool.install(|| {
        Plan::build(
            systems,
            PlanInput {
                root,
                dirs,
                facts: &facts,
                data: &data,
                packages: &packages,
                environment,
                allocator: &allocator,
                file_system: &file_system,
                state,
                now,
                opts,
                git_system,
                scope,
                select: |_| true,
            },
        )
    })?;

    file_system.validate()?;

    if !errors.is_empty() {
        report_failures(scope, errors.into_iter().map(|e| (e.system, e.error)));
        return Err(Message::FailedSystems.into());
    }

    if opts.dry_run() {
        return print_plan(scope, fs, &plan, opts, &data, state);
    }

    let check = plan.check(fs, &data, state)?;

    check.guard(opts.force, scope)?;

    check.record(state);

    plan.execute(Execute {
        fs,
        pool: &pool,
        config,
        now,
        data: &data,
        packages: &packages,
        state,
        db,
        git_system,
        http,
        scope,
    })
}

/// Report each failure as a step of its own, which failed with its error.
fn report_failures<N>(scope: &Scope, failures: impl IntoIterator<Item = (N, Error)>)
where
    N: fmt::Display,
{
    for (name, error) in failures {
        scope.step(name).fail_with(&error);
    }
}

/// Print the plan in the requested format.
fn print_plan(
    scope: &Scope,
    fs: &Filesystem,
    plan: &Plan,
    opts: &Opts,
    data: &Data,
    state: &State<'_>,
) -> Result<(), Error> {
    let report = plan.report(fs, data, state)?;

    match opts.plan_format.unwrap_or_default() {
        PlanFormat::Text => report.print(scope),
        PlanFormat::Json => {
            let mut out = serde_json::to_vec_pretty(&report).context(Message::WritingPlan)?;
            out.push(b'\n');
            scope.print(fanfare::Data::new(out));
        }
        PlanFormat::Dot => {
            let mut out = Vec::new();
            report.write_dot(&mut out).context(Message::WritingPlan)?;
            scope.print(fanfare::Data::new(out));
        }
    }

    Ok(())
}

/// Update the configuration repository, if `refresh` has passed since it was
/// last checked or it is to be reset.
///
/// Without `refresh` the configuration cannot be read. Nothing can be applied
/// then, so a check, which may bring one that can, is always due.
fn try_update(
    apply: &Apply<'_>,
    refresh: Option<Duration>,
    stored: &DiskState,
) -> Result<Update, Error> {
    let &Apply {
        root,
        now,
        opts,
        git_system,
        scope,
        ..
    } = apply;

    if !opts.reset_repos
        && let Some(refresh) = refresh
        && let Some(checked) = stored.last_update.get(CHECKED)
        && !checked.is_older_than(now, refresh)
    {
        return Ok(Update::Unchecked);
    }

    if !opts.prompt(scope, "Do you want to check for updates?", true)? {
        return Ok(Update::Unchecked);
    }

    scope.step("checking for updates").run(|scope| {
        let git = match check(scope, git_system, root) {
            Ok(Some(git)) => git,
            Ok(None) => {
                scope.result("already up to date");
                return Ok(Update::Current);
            }
            // Such as when offline, which should not stop anything else.
            Err(error) => {
                scope.warning(format_args!("not updating the configuration: {error:#}"));
                return Ok(Update::Unchecked);
            }
        };

        if pull(scope, &*git, opts.reset_repos)? {
            scope.result("updated");
            Ok(Update::Pulled)
        } else {
            scope.result("already up to date");
            Ok(Update::Current)
        }
    })
}

/// Fetch the upstream of the repository at `root`, returning the repository if
/// there is something to pull.
fn check(
    scope: &Scope,
    git_system: &dyn GitSystem,
    root: &Path,
) -> Result<Option<Box<dyn Git>>, Error> {
    let git = git_system.open(root)?;
    let behind = git.needs_update(scope)?;
    Ok(behind.then_some(git))
}

/// Update to what was fetched, returning `true` if it moved to another commit.
fn pull(scope: &Scope, git: &dyn Git, reset: bool) -> Result<bool, Error> {
    if reset {
        git.force_update()?;
        return Ok(true);
    }

    git.update(scope)
}

#[cfg(test)]
mod tests;
