use because::Context as _;
use clap::Parser as _;
use directories::BaseDirs;
use fanfare::{App, Flags, List, Scope};

use quickcfg::{
    Config, Db, Dirs, DiskState, Error, Legacy, Message, Timestamp, add_path, apply, config, edit,
    git, http, migrate,
    opts::{Action, Opts, PathAction},
    packages, self_update, sync, verify,
};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
#[allow(clippy::disallowed_types, reason = "handed to everything else")]
use terrarium::Real;
use terrarium::{DirBuilder, Filesystem};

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

fn try_main(scope: &Scope, mut opts: Opts) -> Result<ExitCode, Error> {
    // The only one of the program, which everything else is given.
    #[allow(clippy::disallowed_types, reason = "this is where it is made")]
    let fs = &Filesystem::from(Real::new());
    let base_dirs = BaseDirs::new();

    if let Some(Action::Edit { path }) = &opts.action {
        if opts.init.is_some() || opts.paths || opts.self_update || opts.dry_run() {
            return Err(Message::EditOptions.into());
        }

        let root = opts.root(base_dirs.as_ref())?;

        if !fs.is_dir(&root) {
            return Err(Message::MissingRoot(root).into());
        }

        let config_path = Config::edit_path(fs, &root)?;

        let files = match path {
            Some(path) => edit_sources(scope, fs, path, &root, &config_path, base_dirs.as_ref())?,
            None => vec![config_path],
        };

        let git = edit_repository(fs, &root)?;

        let commit = match &git {
            Some(git) => {
                let cwd = fs.current_dir().context(Message::CurrentDirectory)?;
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
            || opts.reset_repos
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
            || opts.reset_repos
            || opts.updates_only
        {
            return Err(Message::PathOptions.into());
        }

        let root = opts.root(base_dirs.as_ref())?;

        if !fs.is_dir(&root) {
            return Err(Message::MissingRoot(root).into());
        }

        let base_dirs = base_dirs.as_ref().context(Message::MissingBaseDirs)?;
        let git_system = git::setup()?;

        let git = git_system.open(&root)?;

        add_path::run(add_path::AddPath {
            fs,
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
            || opts.reset_repos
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
        migrate::run(scope, fs, &root, m.dry_run || opts.dry_run())?;
        return Ok(ExitCode::SUCCESS);
    }

    if let Some(Action::Sync) = &opts.action {
        try_sync(scope, fs, &opts, &root)?;
        return Ok(ExitCode::SUCCESS);
    }

    if let Some(Action::Verify) = &opts.action {
        if !fs.is_dir(&root) {
            return Err(Message::MissingRoot(root).into());
        }

        // A copy in memory, so that nothing is written.
        let db = Db::snapshot(&db_path)?;
        let dirs = base_dirs.as_ref().map(Dirs::from);

        verify::run(verify::Verify {
            fs,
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

    if !fs.is_dir(&root)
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

    if !fs.is_dir(&root) {
        return Err(Message::MissingRoot(root).into());
    }

    let Some(db) = open_db(scope, fs, &opts, &state_path, &state_dir, &db_path)? else {
        return Ok(ExitCode::SUCCESS);
    };

    apply::run(apply::Apply {
        fs,
        root: &root,
        dirs: base_dirs.as_ref().map(Dirs::from).as_ref(),
        db: &db,
        global_excludes: true,
        now: Timestamp::now(),
        opts: &opts,
        git_system: &*git_system,
        http: &http::Network,
        packages: &packages::detect,
        scope,
    })?;

    Ok(ExitCode::SUCCESS)
}

/// Open the state database, importing any legacy state beside it.
///
/// Returns `None` if the legacy state is invalid and the user wants to keep it.
fn open_db(
    scope: &Scope,
    fs: &Filesystem,
    opts: &Opts,
    state_path: &Path,
    state_dir: &Path,
    db_path: &Path,
) -> Result<Option<Db>, Error> {
    if !opts.dry_run() && !fs.is_dir(state_dir) {
        fs.create_dir_with(state_dir, &DirBuilder::new())
            .with_context(|| Message::CreatingDirectory(state_dir.to_owned()))?;
    }

    let db = if opts.dry_run() {
        Db::snapshot(db_path)?
    } else {
        Db::open(db_path)?
    };

    match db.import(fs, state_path, opts.dry_run())? {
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

                fs.remove_file(state_path)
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
fn try_sync(scope: &Scope, fs: &Filesystem, opts: &Opts, root: &Path) -> Result<(), Error> {
    if !fs.is_dir(root) {
        return Err(Message::MissingRoot(root.to_owned()).into());
    }

    let git = git::setup()?.open(root)?;
    let state_dir = root.join(".state");

    let Some(db) = open_db(
        scope,
        fs,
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
    fs: &Filesystem,
    path: &Path,
    root: &Path,
    config_path: &Path,
    base_dirs: Option<&BaseDirs>,
) -> Result<Vec<PathBuf>, Error> {
    let cwd = fs.current_dir().context(Message::CurrentDirectory)?;
    let state = Db::snapshot(&root.join(".state").join("qc.db"))?.load()?;
    let dirs = base_dirs.map(Dirs::from);

    let lookup = edit::Lookup {
        cwd: &cwd,
        root,
        config: config_path,
        dirs: dirs.as_ref(),
    };

    let sources = lookup.sources(&state, path, |path| fs.is_file(path))?;

    if let Some(note) = sources.note {
        scope.note(note);
    }

    Ok(sources.files)
}

/// The repository in which to commit what `qc edit` changes, `None` if the
/// configuration root is not one.
fn edit_repository(fs: &Filesystem, root: &Path) -> Result<Option<Box<dyn git::Git>>, Error> {
    if !fs.exists(root.join(".git")) {
        return Ok(None);
    }

    Ok(Some(git::setup()?.open(root)?))
}

/// Try to initialize the repository from the given path.
fn try_init(git_system: &dyn git::GitSystem, url: &str, root: &Path) -> Result<(), Error> {
    let _ = git::GitSystem::clone(git_system, url, root)?;
    Ok(())
}
