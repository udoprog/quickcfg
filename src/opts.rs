//! Set up options.

use because::Context as _;
use clap::{Parser, Subcommand};
use directories::BaseDirs;
use fanfare::Scope;
use std::path::{Component, Path, PathBuf};

use crate::add_path::Os;
use crate::error::{Message, Result};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Configure your system, quickly!
#[derive(Parser)]
#[command(author = "John-John Tedro <udoprog@tedro.se>", version)]
pub struct Opts {
    #[command(subcommand)]
    pub action: Option<Action>,
    /// Run using the given path as a configuration root.
    #[arg(long, name = "dir", global = true)]
    pub root: Option<PathBuf>,
    /// Initialize against the given repository.
    #[arg(long, name = "url")]
    pub init: Option<String>,
    /// Print paths used by quickcfg.
    #[arg(long)]
    pub paths: bool,
    /// Replace `qc` with the latest release, then exit. With `--plan`, only
    /// check whether one is available; with `--force`, reinstall it even
    /// when up to date.
    #[arg(long)]
    pub self_update: bool,
    /// Overwrite and remove files even if they were changed outside of qc.
    #[arg(long)]
    pub force: bool,
    /// Reset the configuration repository and `git-sync` checkouts which are
    /// behind `origin` to it, discarding their local commits and changes.
    /// Checks all of them, even if that is not due.
    #[arg(long)]
    pub reset_repos: bool,
    /// Enable debug logging.
    #[arg(long)]
    pub debug: bool,
    /// Force to run in non-interactive mode.
    #[arg(long)]
    pub non_interactive: bool,
    /// Only run if there are updates.
    #[arg(long)]
    pub updates_only: bool,
    /// Print what would be done without changing anything.
    #[arg(long, alias = "dry-run")]
    pub plan: bool,
    /// Format of the printed plan. Implies `--plan`.
    #[arg(long, value_enum, name = "format")]
    pub plan_format: Option<PlanFormat>,
    /// Show content diffs in full, rather than cut in a terminal. Also shows
    /// every step and what the programs which are run print.
    #[arg(long, global = true)]
    pub full_diff: bool,
}

#[derive(clap::Args)]
pub struct Migrate {
    /// Print the files that would be written without changing anything.
    #[arg(long)]
    pub dry_run: bool,
}

/// Something to do instead of applying the configuration.
#[derive(Subcommand)]
pub enum Action {
    /// Open quickcfg.toml, or the sources of a file, in $VISUAL or $EDITOR.
    ///
    /// Each file the editor changes is then committed.
    Edit {
        /// A file written by qc, to edit what it is written from.
        path: Option<PathBuf>,
    },
    /// Convert quickcfg.yml and the hierarchy files it names to TOML.
    Migrate(Migrate),
    /// Compare the files written by qc with what is on disk.
    Verify,
    /// Pull the configuration repository, rebasing local commits, then push
    /// them.
    Sync,
    /// Change the directories added to `PATH`.
    #[command(subcommand)]
    Path(PathAction),
}

/// What `qc path` does.
#[derive(Subcommand)]
pub enum PathAction {
    /// Add directories to the `path` system in quickcfg.toml and commit it.
    /// Each is only added to `PATH` where it exists.
    Add(PathAdd),
}

#[derive(clap::Args)]
pub struct PathAdd {
    /// Only add them on this operating system, in an `only-for` system.
    #[arg(long, value_enum)]
    pub os: Option<Os>,
    /// The directories to add.
    #[arg(required = true, value_name = "DIR")]
    pub dirs: Vec<PathBuf>,
}

/// Output format for `--plan`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, clap::ValueEnum)]
pub enum PlanFormat {
    #[default]
    Text,
    Json,
    /// The unit graph in graphviz dot format.
    Dot,
}

impl Opts {
    /// Test if we should only plan, without changing anything.
    pub fn dry_run(&self) -> bool {
        self.plan || self.plan_format.is_some()
    }

    /// Find root directory based on options, as an absolute path.
    pub fn root(&self, base_dirs: Option<&BaseDirs>) -> Result<PathBuf> {
        match self.root.as_ref() {
            Some(root) => absolute(root),
            None => match base_dirs {
                Some(base_dirs) => Ok(base_dirs.config_dir().join("quickcfg")),
                None => Err(Message::MissingBaseDirs.into()),
            },
        }
    }

    /// Prompt for yes/no.
    pub fn prompt(&self, scope: &Scope, question: &str, default: bool) -> Result<bool> {
        use std::io::{self, Write};

        if self.non_interactive {
            return Ok(default);
        }

        let _terminal = scope.interactive().reads_input();

        let stdin = io::stdin();
        let mut stdout = io::stdout();
        let mut input = String::new();

        let p = if default { "[Y/n]" } else { "[y/N]" };
        let asking = || Message::Prompting(question.to_owned());

        loop {
            write!(stdout, "{question} {p} ").with_context(asking)?;
            stdout.flush().with_context(asking)?;

            input.clear();
            stdin.read_line(&mut input).with_context(asking)?;

            match input.to_lowercase().as_str().trim() {
                // NB: default.
                "" => return Ok(default),
                "y" | "ye" | "yes" => return Ok(true),
                "n" | "no" => return Ok(false),
                _ => {
                    writeln!(stdout, "Please respond with 'yes' or 'no' (or 'y' or 'n')")
                        .with_context(asking)?;
                }
            }
        }
    }

    /// Prompt for input.
    pub fn input(&self, scope: &Scope, prompt: &str) -> Result<Option<String>> {
        use std::io::{self, Write};

        if self.non_interactive {
            return Ok(None);
        }

        let _terminal = scope.interactive().reads_input();

        let stdin = io::stdin();
        let mut stdout = io::stdout();

        let asking = || Message::Prompting(prompt.to_owned());

        write!(stdout, "{prompt} ").with_context(asking)?;
        stdout.flush().with_context(asking)?;

        let mut input = String::new();
        stdin.read_line(&mut input).with_context(asking)?;

        Ok(Some(input.trim().to_string()))
    }
}

/// Make `path` absolute, keeping any symlinks named in it as they are.
#[allow(
    clippy::disallowed_methods,
    reason = "a filesystem can not make a path absolute without looking it up"
)]
fn absolute(path: &Path) -> Result<PathBuf> {
    let making = || Message::MakingAbsolute(path.to_owned());

    let path = match path.components().next() {
        Some(Component::CurDir | Component::ParentDir) => {
            let cwd = std::env::current_dir().context(Message::CurrentDirectory)?;
            from_directory(cwd, path)
        }
        _ => path.to_owned(),
    };

    std::path::absolute(path).with_context(making)
}

/// Join `path` to the current directory `cwd`, applying any leading `.` and
/// `..`.
///
/// A current directory has no symlinks in it, so its parent is the one before
/// it. Keeping the `..` would make links depend on `cwd` still being there.
fn from_directory(mut cwd: PathBuf, path: &Path) -> PathBuf {
    let mut rest = path.components().peekable();

    while let Some(c) = rest.next_if(|c| matches!(c, Component::CurDir | Component::ParentDir)) {
        if c == Component::ParentDir {
            cwd.pop();
        }
    }

    cwd.extend(rest);
    cwd
}

#[cfg(test)]
mod tests {
    use super::{Action, Opts, Os, PathAction, from_directory};
    use clap::{CommandFactory, Parser};
    use std::path::{Path, PathBuf};

    #[test]
    fn leading_parents_leave_the_current_directory() {
        let from = |path| from_directory(PathBuf::from("/home/me/work"), Path::new(path));

        assert_eq!(from("../cfg"), Path::new("/home/me/cfg"));
        assert_eq!(from("./../../cfg"), Path::new("/home/cfg"));
        assert_eq!(from("./cfg"), Path::new("/home/me/work/cfg"));
        // Past a named directory it is left, since that might be a symlink.
        assert_eq!(from("../a/../cfg"), Path::new("/home/me/a/../cfg"));
    }

    #[test]
    fn parse_migrate() {
        Opts::command().debug_assert();

        let opts =
            Opts::try_parse_from(["qc", "--root", "cfg", "migrate", "--dry-run"]).expect("parses");
        assert!(matches!(&opts.action, Some(Action::Migrate(m)) if m.dry_run));
        assert!(!opts.dry_run());

        let opts = Opts::try_parse_from(["qc", "--plan"]).expect("parses");
        assert!(opts.action.is_none());
    }

    #[test]
    fn parse_path_add() {
        let opts = Opts::try_parse_from([
            "qc", "--root", "cfg", "path", "add", "--os", "linux", "a", "~/b",
        ])
        .expect("parses");

        let Some(Action::Path(PathAction::Add(add))) = &opts.action else {
            panic!("not `path add`");
        };

        assert_eq!(add.os, Some(Os::Linux));
        assert_eq!(add.dirs, [PathBuf::from("a"), PathBuf::from("~/b")]);
        assert_eq!(opts.root, Some(PathBuf::from("cfg")));

        assert!(Opts::try_parse_from(["qc", "path", "add"]).is_err());
    }

    #[test]
    fn parse_verify() {
        let opts = Opts::try_parse_from(["qc", "verify", "--full-diff"]).expect("parses");
        assert!(matches!(opts.action, Some(Action::Verify)));
        assert!(opts.full_diff);
    }
}
