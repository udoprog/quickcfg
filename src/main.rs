use anstyle::{AnsiColor, Style};
use because::Context as _;
use directories::BaseDirs;

use quickcfg::{
    Config, Db, Dirs, DiskState, Error, FileSystem, Legacy, Message, State, Timestamp, config,
    edit, environment as e,
    facts::Facts,
    git,
    hierarchy::{self, Data},
    migrate,
    opts::{self, Action, Opts, PlanFormat},
    packages,
    plan::{Plan, PlanInput, TextOptions},
    progress::{self, Progress},
    self_update, stage, sync, system,
    unit::{SystemUnit, UnitAllocator, UnitInput},
    verify,
};
use std::collections::HashSet;
use std::fs;
use std::io::{self, IsTerminal as _};
use std::path::{Path, PathBuf};
use std::time::Instant;

const ERROR: Style = AnsiColor::Red.on_default().bold();
const DIM: Style = Style::new().dimmed();

/// Print an error to stderr, followed by everything which caused it.
fn report_error(error: &Error) {
    // There is nowhere left to report a failure to write to stderr.
    let _ = write_error(&mut anstream::stderr().lock(), error);
}

fn write_error(out: &mut dyn io::Write, error: &dyn std::error::Error) -> io::Result<()> {
    writeln!(out, "{ERROR}Error:{ERROR:#} {error}")?;

    let causes = std::iter::successors(error.source(), |e| e.source()).collect::<Vec<_>>();

    if causes.is_empty() {
        return Ok(());
    }

    writeln!(out, "\n{DIM}Caused by:{DIM:#}")?;

    for (index, cause) in causes.iter().enumerate() {
        let mut prefix = match causes.len() {
            1 => String::from("    "),
            _ => format!("    {index}: "),
        };

        // Causes such as the output of a command span several lines.
        for line in cause.to_string().lines() {
            writeln!(out, "{prefix}{line}")?;
            prefix = " ".repeat(prefix.len());
        }
    }

    Ok(())
}

fn main() {
    use std::process;

    if let Err(e) = try_main() {
        report_error(&e);
        process::exit(1);
    }
}

fn try_main() -> Result<(), Error> {
    let logger = pretty_env_logger::formatted_builder()
        .parse_filters("trace")
        .build();
    progress::init_logger(Box::new(logger)).context(Message::SettingUpLogging)?;
    log::set_max_level(log::LevelFilter::Trace);

    let base_dirs = BaseDirs::new();

    let mut opts = opts::opts()?;

    log::set_max_level(if opts.debug {
        log::LevelFilter::Trace
    } else {
        log::LevelFilter::Info
    });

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
            Some(path) => edit_sources(path, &root, &config_path, base_dirs.as_ref())?,
            None => vec![config_path],
        };

        std::process::exit(edit::run(&files)?);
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
        self_update::run(self_update::SelfUpdate {
            force: opts.force,
            plan: opts.dry_run(),
            live: !opts.non_interactive && std::io::stderr().is_terminal(),
        })?;

        return Ok(());
    }

    let root = opts.root(base_dirs.as_ref())?;

    let config_path = root.join(config::CONFIG);
    let state_path = root.join(".state.yml");
    let state_dir = root.join(".state");
    let db_path = state_dir.join("qc.db");

    if opts.paths {
        println!("OS: {}", std::env::consts::OS);
        println!("Root: {}", root.display());
        println!("Configuration File: {}", config_path.display());
        println!("State Database: {}", db_path.display());
        println!("State Dir: {}", state_dir.display());
        return Ok(());
    }

    if let Some(Action::Migrate(m)) = &opts.action {
        return migrate::run(&root, m.dry_run || opts.dry_run());
    }

    if let Some(Action::Sync) = &opts.action {
        return try_sync(&opts, &root);
    }

    if let Some(Action::Verify) = &opts.action {
        if !root.is_dir() {
            return Err(Message::MissingRoot(root).into());
        }

        // A copy in memory, so that nothing is written.
        let db = Db::snapshot(&db_path)?;
        let dirs = base_dirs.as_ref().map(Dirs::from);

        return verify::run(
            verify::Verify {
                root: &root,
                dirs: dirs.as_ref(),
                db: &db,
                opts: &opts,
            },
            &mut anstream::AutoStream::auto(io::stdout().lock()),
        );
    }

    if opts.dry_run() && opts.init.is_some() {
        return Err(Message::InitWithPlan.into());
    }

    if !root.is_dir()
        && !opts.dry_run()
        && opts.init.is_none()
        && opts.prompt(
            "No configuration directory, would you like to set it up?",
            true,
        )?
    {
        opts.init = opts.input("[Git Repository]")?;
    }

    let git_system = git::setup()?;

    if let Some(init) = opts.init.as_ref() {
        log::info!("Initializing {} from {}", root.display(), init);
        try_init(&*git_system, init, &root)?;
    } else {
        log::trace!("Using config from {}", root.display());
    }

    if !root.is_dir() {
        return Err(Message::MissingRoot(root).into());
    }

    let config = Config::load(&root)?.unwrap_or_default();
    let now = Timestamp::now();

    let Some(db) = open_db(&opts, &state_path, &state_dir, &db_path)? else {
        return Ok(());
    };

    let mut state = db.load()?.into_state(&config, now);

    let result = try_apply_config(
        &*git_system,
        &opts,
        &config,
        now,
        base_dirs.as_ref().map(Dirs::from).as_ref(),
        &root,
        &state_dir,
        &mut state,
    );

    if opts.dry_run() {
        return result;
    }

    if let Some(serialized) = state.serialize() {
        log::trace!("Writing state: {}", db_path.display());
        db.save(&serialized)?;
    }

    result
}

/// Open the state database, importing any legacy state beside it.
///
/// Returns `None` if the legacy state is invalid and the user wants to keep it.
fn open_db(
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
            log::error!("Invalid disk state `{}`: {}", state_path.display(), err);

            if !opts.dry_run() {
                if !opts.prompt("Remove it?", true)? {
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
fn try_sync(opts: &Opts, root: &Path) -> Result<(), Error> {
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

    let outcome = sync::run(&*git, record, sync::push)?;

    match (outcome.updated, outcome.pushed) {
        (false, false) => log::info!("Already up to date"),
        (true, false) => log::info!("Updated from upstream"),
        (false, true) => log::info!("Pushed local commits"),
        (true, true) => log::info!("Updated from upstream and pushed local commits"),
    }

    log::info!("Run `qc` to apply the configuration");
    Ok(())
}

/// The files to edit to change what `qc` has written to `path`.
fn edit_sources(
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
        println!("{note}");
    }

    Ok(sources.files)
}

/// Try to initialize the repository from the given path.
fn try_init(git_system: &dyn git::GitSystem, url: &str, root: &Path) -> Result<(), Error> {
    let _ = git::GitSystem::clone(git_system, url, root)?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
/// Internal method to try to apply the given configuration.
fn try_apply_config(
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
        log::info!("Dry run: not checking for configuration updates");
    } else if !try_update_config(git_system, opts, config, now, root, state)? {
        // if we only want to run on updates, exit now.
        if opts.updates_only {
            return Ok(());
        }
    } else if opts.updates_only {
        log::info!("Updated found, running...");
    }

    let facts = Facts::load().context(Message::LoadingFacts)?;
    let environment = e::Real;
    let data = hierarchy::load(&config.hierarchy, root, &facts, environment)
        .with_context(|| Message::LoadingHierarchy(root.to_owned()))?;

    let packages = packages::detect(&facts)?;

    let allocator = UnitAllocator::default();

    let file_system = FileSystem::new(state_dir, &allocator, &data);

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
            },
        )
    })?;

    file_system.validate()?;

    if !errors.is_empty() {
        for e in errors {
            log::error!("System failed: {}", e.system);
            report_error(&e.error);
        }

        return Err(Message::FailedSystems.into());
    }

    if opts.dry_run() {
        return print_plan(&plan, opts, &data, state);
    }

    let check = plan.check(&data, state)?;

    check.guard(
        opts.force,
        &mut anstream::AutoStream::auto(std::io::stderr().lock()),
        &TextOptions {
            full_diff: opts.full_diff,
        },
    )?;

    for (uri, file) in check.adopt {
        state.record_file(uri, file);
    }

    let live = !opts.non_interactive && std::io::stdout().is_terminal();

    // Progress lines replace the info logged by each unit.
    if !opts.debug {
        log::set_max_level(log::LevelFilter::Warn);
    }

    let result = execute(
        &pool, plan, live, config, now, &data, &packages, state, git_system,
    );

    if !opts.debug {
        log::set_max_level(log::LevelFilter::Info);
    }

    result
}

/// Print the plan in the requested format.
fn print_plan(plan: &Plan, opts: &Opts, data: &Data, state: &State<'_>) -> Result<(), Error> {
    use std::io::Write;

    let report = plan.report(data, state)?;
    let stdout = std::io::stdout();

    match opts.plan_format.unwrap_or_default() {
        PlanFormat::Text => {
            let options = TextOptions {
                full_diff: opts.full_diff,
            };

            report
                .write_text(&mut anstream::AutoStream::auto(stdout.lock()), &options)
                .context(Message::WritingPlan)?;
        }
        PlanFormat::Json => {
            let mut out = stdout.lock();
            serde_json::to_writer_pretty(&mut out, &report).context(Message::WritingPlan)?;
            writeln!(out).context(Message::WritingPlan)?;
        }
        PlanFormat::Dot => report
            .write_dot(&mut stdout.lock())
            .context(Message::WritingPlan)?,
    }

    Ok(())
}

/// Run every stage of the plan in order.
///
/// A unit runs only once all of its dependencies have run successfully.
#[allow(clippy::too_many_arguments)]
fn execute(
    pool: &rayon::ThreadPool,
    plan: Plan,
    live: bool,
    config: &Config,
    now: Timestamp,
    data: &Data,
    packages: &packages::Provider,
    state: &mut State<'_>,
    git_system: &dyn git::GitSystem,
) -> Result<(), Error> {
    use rayon::prelude::*;

    let mut provided = HashSet::new();
    let mut errors = Vec::new();
    let mut skipped = Vec::new();

    let stages = plan.schedule.stages.len();
    let units = plan
        .schedule
        .stages
        .iter()
        .flat_map(|s| &s.units)
        .chain(&plan.schedule.unscheduled)
        .filter(|u| u.unit().kind() != "System")
        .count();

    let progress = Progress::new(live, units, stages);

    for (i, stage) in (1usize..).zip(plan.schedule.stages) {
        let (ready, blocked): (Vec<SystemUnit>, Vec<SystemUnit>) = stage
            .units
            .into_iter()
            .partition(|u| u.dependencies.iter().all(|d| provided.contains(d)));

        for unit in &blocked {
            progress.skip(unit);
        }

        skipped.extend(blocked);

        if ready.is_empty() {
            continue;
        }

        let count = progress.stage(i, stage.thread_local, &ready);
        let started = Instant::now();

        if log::log_enabled!(log::Level::Trace) {
            log::trace!(
                "Running stage #{} ({} unit(s)) (thread_local: {})",
                i,
                ready.len(),
                stage.thread_local
            );

            for (i, unit) in ready.iter().enumerate() {
                log::trace!("{:2}: {}", i, unit);
            }
        }

        let results = if stage.thread_local {
            let mut results = Vec::with_capacity(ready.len());

            for unit in ready {
                let mut s = State::new(config, now);

                let res = progress.run(&unit, || {
                    unit.apply(UnitInput {
                        data,
                        packages,
                        read_state: state,
                        state: &mut s,
                        now,
                        git_system,
                    })
                });

                state.extend(s);
                results.push((res, unit));
            }

            results
        } else {
            let results = pool.install(|| {
                ready
                    .into_par_iter()
                    .map(|unit| {
                        let mut s = State::new(config, now);

                        let res = progress.run(&unit, || {
                            unit.apply(UnitInput {
                                data,
                                packages,
                                read_state: state,
                                state: &mut s,
                                now,
                                git_system,
                            })
                        });

                        (res, unit, s)
                    })
                    .collect::<Vec<_>>()
            });

            let mut out = Vec::with_capacity(results.len());

            for (res, unit, s) in results {
                state.extend(s);
                out.push((res, unit));
            }

            out
        };

        for (res, unit) in results {
            match res {
                Ok(()) => stage::provide(&mut provided, &unit),
                Err(e) => errors.push((unit, e)),
            }
        }

        progress.stage_done(i, stage.thread_local, count, started.elapsed());
    }

    for unit in &plan.schedule.unscheduled {
        progress.skip(unit);
    }

    progress.finish();

    if !errors.is_empty() {
        for (i, (unit, e)) in errors.into_iter().enumerate() {
            log::error!("{:2}: {}", i, unit);
            report_error(&e);
        }

        return Err(Message::FailedUnits.into());
    }

    skipped.extend(plan.schedule.unscheduled);

    if !skipped.is_empty() {
        if log::log_enabled!(log::Level::Trace) {
            log::trace!("Unable to schedule the following units:");

            for (i, unit) in skipped.into_iter().enumerate() {
                log::trace!("{:2}: {}", i, unit);
            }
        }

        return Err(Message::Unscheduled.into());
    }

    Ok(())
}

/// Try to update config from git.
///
/// Returns `true` if we have successfully downloaded a new update. `false` otherwise.
fn try_update_config(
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

        log::info!("{}s since last git update...", duration.as_secs());
    };

    if !opts.prompt("Do you want to check for updates?", true)? {
        return Ok(false);
    }

    if !git_system.test()? {
        log::warn!("no working git command found");
        state.touch("git");
        return Ok(false);
    }

    let git = git_system.open(root)?;

    if !git.needs_update()? {
        state.touch("git");
        return Ok(false);
    }

    let updated = if opts.force {
        git.force_update()?;
        true
    } else {
        git.update()?
    };

    state.touch("git");
    Ok(updated)
}

#[cfg(test)]
mod tests {
    use super::write_error;

    #[derive(Debug)]
    struct Failure(&'static str, Option<Box<Failure>>);

    impl std::fmt::Display for Failure {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str(self.0)
        }
    }

    impl std::error::Error for Failure {
        fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
            self.1
                .as_deref()
                .map(|e| e as &(dyn std::error::Error + 'static))
        }
    }

    fn written(error: &Failure) -> String {
        let mut out = anstream::StripStream::new(Vec::new());
        write_error(&mut out, error).unwrap();
        String::from_utf8(out.into_inner()).unwrap()
    }

    #[test]
    fn errors_are_written_with_their_causes() {
        let leaf = |message| Failure(message, None);
        let caused = |message, cause| Failure(message, Some(Box::new(cause)));

        assert_eq!(written(&leaf("top")), "Error: top\n");

        assert_eq!(
            written(&caused("top", leaf("root"))),
            "Error: top\n\nCaused by:\n    root\n"
        );

        assert_eq!(
            written(&caused("top", caused("middle", leaf("root\nstderr")))),
            "Error: top\n\nCaused by:\n    0: middle\n    1: root\n       stderr\n"
        );
    }
}
