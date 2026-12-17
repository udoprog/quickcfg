use because::Context as _;
use clap::Parser as _;
use directories::BaseDirs;
use fanfare::{App, Flags, List, Scope};

use quickcfg::{
    Config, Db, Dirs, DiskState, Error, FileSystem, Legacy, Message, State, Timestamp, add_path,
    config, edit, environment as e,
    facts::Facts,
    git,
    hierarchy::{self, Data},
    migrate,
    opts::{Action, Opts, PathAction, PlanFormat},
    packages,
    plan::{Execute, Plan, PlanInput},
    self_update, sync, system,
    unit::UnitAllocator,
    verify,
};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use terrarium::{Filesystem, RealFs};

fn main() -> ExitCode {
    let opts = Opts::parse();

    // `--debug` has always shown everything which is logged.
    let mut flags = Flags::default();
    flags.trace = opts.debug;
    flags.plain = opts.non_interactive;
    // fanfare cuts long diffs in a terminal unless it is verbose.
    flags.verbose = opts.full_diff;

    let app = App::builder("qc").crates(["quickcfg"]).flags(flags).start();

    app.run(|scope| try_main(scope, opts))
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

fn try_main(scope: &Scope, mut opts: Opts) -> Result<ExitCode, Error> {
    let base_dirs = BaseDirs::new();

    if let Some(Action::Edit { path }) = &opts.action {
        if opts.init.is_some() || opts.paths || opts.self_update || opts.dry_run() {
            return Err(Message::EditOptions.into());
        }

        let root = opts.root(base_dirs.as_ref())?;

        if !root.is_dir() {
            return Err(Message::MissingRoot(root).into());
        }

        let config_path = Config::edit_path(&root)?;

        let files = match path {
            Some(path) => edit_sources(scope, path, &root, &config_path, base_dirs.as_ref())?,
            None => vec![config_path],
        };

        let git = edit_repository(scope, &root)?;

        let commit = match &git {
            Some(git) => {
                let cwd = std::env::current_dir().context(Message::CurrentDirectory)?;
                Some(edit::Commit::new(&**git, &cwd, &root, &files)?)
            }
            None => None,
        };

        let code = edit::run(scope, &files)?;

        // An editor exits with an error to abandon the edit.
        if code == 0
            && let Some(commit) = commit
        {
            commit.run(scope)?;
        }

        return Ok(ExitCode::from(u8::try_from(code).unwrap_or(1)));
    }

    if let Some(Action::Sync) = &opts.action
        && (opts.init.is_some()
            || opts.paths
            || opts.self_update
            || opts.dry_run()
            || opts.force
            || opts.updates_only)
    {
        return Err(Message::SyncOptions.into());
    }

    if let Some(Action::Path(PathAction::Add(add))) = &opts.action {
        if opts.init.is_some()
            || opts.paths
            || opts.self_update
            || opts.dry_run()
            || opts.force
            || opts.updates_only
        {
            return Err(Message::PathOptions.into());
        }

        let root = opts.root(base_dirs.as_ref())?;

        if !root.is_dir() {
            return Err(Message::MissingRoot(root).into());
        }

        let base_dirs = base_dirs.as_ref().context(Message::MissingBaseDirs)?;
        let git_system = git::setup()?;

        if !git_system.test()? {
            return Err(Message::MissingGit.into());
        }

        let git = git_system.open(&root)?;

        add_path::run(add_path::AddPath {
            fs: &RealFs,
            git: &*git,
            root: &root,
            home: base_dirs.home_dir(),
            os: add.os,
            dirs: &add.dirs,
            scope,
        })?;

        return Ok(ExitCode::SUCCESS);
    }

    if let Some(Action::Verify) = &opts.action
        && (opts.init.is_some()
            || opts.paths
            || opts.self_update
            || opts.dry_run()
            || opts.force
            || opts.updates_only)
    {
        return Err(Message::VerifyOptions.into());
    }

    if opts.self_update {
        self_update::run(
            scope,
            self_update::SelfUpdate {
                force: opts.force,
                plan: opts.dry_run(),
            },
        )?;

        return Ok(ExitCode::SUCCESS);
    }

    let root = opts.root(base_dirs.as_ref())?;

    let config_path = root.join(config::CONFIG);
    let state_path = root.join(".state.yml");
    let state_dir = root.join(".state");
    let db_path = state_dir.join("qc.db");

    if opts.paths {
        scope.print(List::new([
            format!("OS: {}", std::env::consts::OS),
            format!("Root: {}", root.display()),
            format!("Configuration File: {}", config_path.display()),
            format!("State Database: {}", db_path.display()),
            format!("State Dir: {}", state_dir.display()),
        ]));
        return Ok(ExitCode::SUCCESS);
    }

    if let Some(Action::Migrate(m)) = &opts.action {
        migrate::run(scope, &root, m.dry_run || opts.dry_run())?;
        return Ok(ExitCode::SUCCESS);
    }

    if let Some(Action::Sync) = &opts.action {
        try_sync(scope, &opts, &root)?;
        return Ok(ExitCode::SUCCESS);
    }

    if let Some(Action::Verify) = &opts.action {
        if !root.is_dir() {
            return Err(Message::MissingRoot(root).into());
        }

        // A copy in memory, so that nothing is written.
        let db = Db::snapshot(&db_path)?;
        let dirs = base_dirs.as_ref().map(Dirs::from);

        verify::run(verify::Verify {
            fs: &RealFs,
            root: &root,
            dirs: dirs.as_ref(),
            db: &db,
            global_excludes: true,
            opts: &opts,
            scope,
        })?;

        return Ok(ExitCode::SUCCESS);
    }

    if opts.dry_run() && opts.init.is_some() {
        return Err(Message::InitWithPlan.into());
    }

    if !root.is_dir()
        && !opts.dry_run()
        && opts.init.is_none()
        && opts.prompt(
            scope,
            "No configuration directory, would you like to set it up?",
            true,
        )?
    {
        opts.init = opts.input(scope, "[Git Repository]")?;
    }

    let git_system = git::setup()?;

    if let Some(init) = opts.init.as_ref() {
        scope.note(format_args!("initializing {} from {init}", root.display()));
        try_init(&*git_system, init, &root)?;
    } else {
        log::trace!("Using config from {}", root.display());
    }

    if !root.is_dir() {
        return Err(Message::MissingRoot(root).into());
    }

    let config = Config::load(&root)?.unwrap_or_default();
    let now = Timestamp::now();

    let Some(db) = open_db(scope, &opts, &state_path, &state_dir, &db_path)? else {
        return Ok(ExitCode::SUCCESS);
    };

    let mut state = db.load()?.into_state(&config, now);

    let result = try_apply_config(
        scope,
        &*git_system,
        &opts,
        &config,
        now,
        base_dirs.as_ref().map(Dirs::from).as_ref(),
        &root,
        &state_dir,
        &mut state,
    );

    if !opts.dry_run()
        && let Some(serialized) = state.serialize()
    {
        log::trace!("Writing state: {}", db_path.display());
        db.save(&serialized)?;
    }

    result?;
    Ok(ExitCode::SUCCESS)
}

/// Open the state database, importing any legacy state beside it.
///
/// Returns `None` if the legacy state is invalid and the user wants to keep it.
fn open_db(
    scope: &Scope,
    opts: &Opts,
    state_path: &Path,
    state_dir: &Path,
    db_path: &Path,
) -> Result<Option<Db>, Error> {
    if !opts.dry_run() && !state_dir.is_dir() {
        fs::create_dir(state_dir)
            .with_context(|| Message::CreatingDirectory(state_dir.to_owned()))?;
    }

    let db = if opts.dry_run() {
        Db::snapshot(db_path)?
    } else {
        Db::open(db_path)?
    };

    match db.import(state_path, opts.dry_run())? {
        Legacy::Missing => {}
        Legacy::Imported => {
            log::trace!("Imported state: {}", state_path.display());
        }
        Legacy::Invalid(err) => {
            scope.warning(format_args!(
                "invalid state file {}: {err}",
                state_path.display()
            ));

            if !opts.dry_run() {
                if !opts.prompt(scope, "Remove it?", true)? {
                    return Ok(None);
                }

                fs::remove_file(state_path)
                    .with_context(|| Message::Removing(state_path.to_owned()))?;
            }
        }
    }

    Ok(Some(db))
}

/// Synchronize the configuration repository without applying it.
///
/// The configuration is not loaded, so that a broken one can be fixed by
/// pulling.
fn try_sync(scope: &Scope, opts: &Opts, root: &Path) -> Result<(), Error> {
    if !root.is_dir() {
        return Err(Message::MissingRoot(root.to_owned()).into());
    }

    let git_system = git::setup()?;

    if !git_system.test()? {
        return Err(Message::MissingGit.into());
    }

    let git = git_system.open(root)?;
    let state_dir = root.join(".state");

    let Some(db) = open_db(
        scope,
        opts,
        &root.join(".state.yml"),
        &state_dir,
        &state_dir.join("qc.db"),
    )?
    else {
        return Ok(());
    };

    let record = || {
        let mut state = DiskState::default();
        state
            .last_update
            .insert(String::from("git"), Timestamp::now());
        db.save(&state)
    };

    let outcome = sync::run(scope, &*git, record, sync::push)?;

    scope.note(match (outcome.updated, outcome.pushed) {
        (false, false) => "already up to date",
        (true, false) => "updated from upstream",
        (false, true) => "pushed local commits",
        (true, true) => "updated from upstream and pushed local commits",
    });

    scope.hint("run `qc` to apply the configuration");
    Ok(())
}

/// The files to edit to change what `qc` has written to `path`.
fn edit_sources(
    scope: &Scope,
    path: &Path,
    root: &Path,
    config_path: &Path,
    base_dirs: Option<&BaseDirs>,
) -> Result<Vec<PathBuf>, Error> {
    let cwd = std::env::current_dir().context(Message::CurrentDirectory)?;
    let state = Db::snapshot(&root.join(".state").join("qc.db"))?.load()?;
    let dirs = base_dirs.map(Dirs::from);

    let lookup = edit::Lookup {
        cwd: &cwd,
        root,
        config: config_path,
        dirs: dirs.as_ref(),
    };

    let sources = lookup.sources(&state, path, Path::is_file)?;

    if let Some(note) = sources.note {
        scope.note(note);
    }

    Ok(sources.files)
}

/// The repository in which to commit what `qc edit` changes, `None` if the
/// configuration root is not one.
fn edit_repository(scope: &Scope, root: &Path) -> Result<Option<Box<dyn git::Git>>, Error> {
    if !root.join(".git").exists() {
        return Ok(None);
    }

    let git_system = git::setup()?;

    if !git_system.test()? {
        scope.warning("git is not installed, so nothing edited will be committed");
        return Ok(None);
    }

    Ok(Some(git_system.open(root)?))
}

/// Try to initialize the repository from the given path.
fn try_init(git_system: &dyn git::GitSystem, url: &str, root: &Path) -> Result<(), Error> {
    let _ = git::GitSystem::clone(git_system, url, root)?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
/// Internal method to try to apply the given configuration.
fn try_apply_config(
    scope: &Scope,
    git_system: &dyn git::GitSystem,
    opts: &Opts,
    config: &Config,
    now: Timestamp,
    dirs: Option<&Dirs>,
    root: &Path,
    state_dir: &Path,
    state: &mut State<'_>,
) -> Result<(), Error> {
    let pool = rayon::ThreadPoolBuilder::new()
        .build()
        .context(Message::ConstructingThreadPool)?;

    if opts.dry_run() {
        scope.note("planning only: not checking for configuration updates");
    } else if !try_update_config(scope, git_system, opts, config, now, root, state)? {
        // if we only want to run on updates, exit now.
        if opts.updates_only {
            return Ok(());
        }
    } else if opts.updates_only {
        scope.note("configuration updated, applying it");
    }

    let facts = Facts::load().context(Message::LoadingFacts)?;
    let environment = e::Real;
    let data = hierarchy::load(&config.hierarchy, root, &facts, environment)
        .with_context(|| Message::LoadingHierarchy(root.to_owned()))?;

    let packages = packages::detect(scope, &facts)?;

    let allocator = UnitAllocator::default();

    let fs: &dyn Filesystem = &RealFs;
    let file_system = FileSystem::new(fs, state_dir, &allocator, &data).with_global_excludes();

    let systems = system::translate(&config.systems);

    let (plan, errors) = pool.install(|| {
        Plan::build(
            &systems,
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
        git_system,
        scope,
    })
}

/// Print the plan in the requested format.
fn print_plan(
    scope: &Scope,
    fs: &dyn Filesystem,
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

/// Try to update config from git.
///
/// Returns `true` if we have successfully downloaded a new update. `false` otherwise.
fn try_update_config(
    scope: &Scope,
    git_system: &dyn git::GitSystem,
    opts: &Opts,
    config: &Config,
    now: Timestamp,
    root: &Path,
    state: &mut State,
) -> Result<bool, Error> {
    if let Some(last_update) = state.last_update("git") {
        let duration = now
            .duration_since(*last_update)
            .context(Message::ComparingTimestamps)?;

        if duration < config.git_refresh {
            return Ok(false);
        }

        log::debug!("{}s since last git update", duration.as_secs());
    };

    if !opts.prompt(scope, "Do you want to check for updates?", true)? {
        return Ok(false);
    }

    scope.step("checking for updates").run(|scope| {
        let updated = update_config(scope, git_system, opts.force, root)?;
        state.touch("git");

        scope.result(if updated {
            "updated"
        } else {
            "already up to date"
        });

        Ok(updated)
    })
}

/// Update the configuration repository at `root` from its upstream.
///
/// Returns `true` if it moved to another commit.
fn update_config(
    scope: &Scope,
    git_system: &dyn git::GitSystem,
    force: bool,
    root: &Path,
) -> Result<bool, Error> {
    if !git_system.test()? {
        scope.warning("no working git command found");
        return Ok(false);
    }

    let git = git_system.open(root)?;

    if !git.needs_update(scope)? {
        return Ok(false);
    }

    if force {
        git.force_update()?;
        return Ok(true);
    }

    git.update(scope)
}

#[cfg(test)]
mod tests {
    use super::report_failures;
    use because::Context as _;
    use fanfare::testing::{Outcome, Recorder};
    use quickcfg::{Error, Message};
    use std::io;

    #[test]
    fn failures_are_steps_with_their_causes() {
        let recorder = Recorder::new();

        let failures = [
            (
                "a",
                Err::<(), _>(io::Error::other("busy"))
                    .context(Message::Removing("/a".into()))
                    .unwrap_err(),
            ),
            ("b", Error::from(Message::FailedUnits)),
        ];

        report_failures(&recorder, failures);
        let described = recorder.end();

        let a = described.task("a");
        assert_eq!(a.outcome(), Outcome::Failed);
        assert_eq!(a.error(), Some("removing /a"));
        assert_eq!(a.causes(), ["busy"]);

        let b = described.task("b");
        assert_eq!(b.outcome(), Outcome::Failed);
        assert_eq!(b.error(), Some("failed to run all units"));
        assert!(b.causes().is_empty());
    }
}
